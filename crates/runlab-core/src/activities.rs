//! Pohledy nad kanonickými aktivitami: párování duplicit z více zdrojů a objem.
use anyhow::Result;
use chrono::NaiveDateTime;
use polars::prelude::*;

/// Dvě aktivity jsou tatáž, pokud začínají do 2 minut od sebe a délka se liší nejvýš o 10 %.
const SAME_START_S: i64 = 120;
const SAME_DURATION_RATIO: f64 = 0.10;

/// Ponechá z každé skupiny stejných aktivit (různé zdroje, stejný běh) jednu: ze zdroje,
/// který je v `trust` nejdřív. Zdroje mimo seznam mají nejnižší důvěru, pak rozhoduje pořadí.
pub fn dedupe(df: &DataFrame, trust: &[&str]) -> Result<DataFrame> {
    let n = df.height();
    if n < 2 {
        return Ok(df.clone());
    }
    let athlete = df.column("athlete_id")?.i64()?.clone();
    let source = df.column("source")?.str()?.clone();
    let start = df.column("start")?.str()?.clone();
    let duration = df.column("duration_s")?.cast(&DataType::Float64)?.f64()?.clone();

    let parse = |i: usize| {
        start.get(i).and_then(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok())
    };
    let rank = |i: usize| {
        let s = source.get(i).unwrap_or("");
        trust.iter().position(|t| *t == s).unwrap_or(trust.len())
    };
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| (athlete.get(i), parse(i)));

    let mut keep = vec![true; n];
    let mut group: Vec<usize> = vec![];
    let close = |group: &[usize]| -> Vec<usize> {
        // vrátí indexy, které se mají zahodit (všechny kromě nejdůvěryhodnějšího)
        let best = *group.iter().min_by_key(|&&i| (rank(i), i)).unwrap();
        group.iter().copied().filter(|&i| i != best).collect()
    };
    for &i in &order {
        let same = group.first().is_some_and(|&g| {
            let (Some(a), Some(b)) = (parse(g), parse(i)) else { return false };
            let dur_ok = match (duration.get(g), duration.get(i)) {
                (Some(x), Some(y)) if x > 0.0 && y > 0.0 => (x - y).abs() / x.max(y) <= SAME_DURATION_RATIO,
                _ => true,
            };
            athlete.get(g) == athlete.get(i)
                && (b - a).num_seconds().abs() <= SAME_START_S
                && dur_ok
                && !group.iter().any(|&k| source.get(k) == source.get(i))
        });
        if !same {
            if group.len() > 1 {
                close(&group).into_iter().for_each(|d| keep[d] = false);
            }
            group.clear();
        }
        group.push(i);
    }
    if group.len() > 1 {
        close(&group).into_iter().for_each(|d| keep[d] = false);
    }
    Ok(df.filter(&BooleanChunked::from_slice("keep".into(), &keep))?)
}

/// Objem běhu po týdnech (`period` = "week") nebo měsících ("month"): km, hodiny, počet, tep.
pub fn volume(activities: &DataFrame, period: &str) -> Result<DataFrame> {
    let out = activities
        .clone()
        .lazy()
        .filter(col("type").eq(lit("running")).or(col("type").eq(lit("trail_running"))))
        .group_by([col(period)])
        .agg([
            (col("distance_m").sum() / lit(1000.0)).alias("km"),
            (col("duration_s").sum() / lit(3600.0)).alias("hours"),
            col("id").count().alias("runs"),
            col("avg_hr").mean().alias("avg_hr"),
            col("distance_m").max().alias("longest_m"),
        ])
        .sort([period], SortMultipleOptions::default())
        .collect()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acts() -> DataFrame {
        df!(
            "id" => ["b:1", "a:1", "a:2", "c:9"],
            "athlete_id" => [1i64, 1, 1, 1],
            "source" => ["b", "a", "a", "c"],
            "start" => ["2026-01-05 07:30:40", "2026-01-05 07:30:00", "2026-01-07 07:30:00", "2026-01-07 18:00:00"],
            "duration_s" => [2900.0, 2880.0, 3600.0, 1200.0],
            "type" => ["running"; 4],
            "week" => ["2026-W02"; 4],
            "distance_m" => [8000.0, 8000.0, 10000.0, 3000.0],
            "avg_hr" => [140.0, 140.0, 145.0, 150.0],
        )
        .unwrap()
    }

    fn ids(df: &DataFrame) -> Vec<String> {
        let mut v: Vec<String> =
            df.column("id").unwrap().str().unwrap().into_iter().flatten().map(String::from).collect();
        v.sort();
        v
    }

    #[test]
    fn sparuje_stejny_beh_z_vice_zdroju_podle_duvery() {
        assert_eq!(ids(&dedupe(&acts(), &["a", "b"]).unwrap()), ["a:1", "a:2", "c:9"]);
        assert_eq!(ids(&dedupe(&acts(), &["b", "a"]).unwrap()), ["a:2", "b:1", "c:9"]);
    }

    #[test]
    fn stejny_zdroj_ani_jiny_beh_se_neslucuje() {
        let mut df = acts();
        df.apply("source", |s| s.str().unwrap().apply(|_| Some("a".into())).into_series()).unwrap();
        assert_eq!(dedupe(&df, &[]).unwrap().height(), 4);
    }

    #[test]
    fn objem_po_tydnech() {
        let v = volume(&dedupe(&acts(), &["a"]).unwrap(), "week").unwrap();
        assert_eq!(v.column("km").unwrap().f64().unwrap().get(0), Some(21.0));
        assert_eq!(v.column("runs").unwrap().cast(&DataType::Int64).unwrap().i64().unwrap().get(0), Some(3));
    }
}
