//! Pohledy nad denním zdravím.
use anyhow::Result;
use polars::prelude::*;

/// Jeden řádek na sportovce a den: ze zdroje, který je v `trust` nejdřív (ostatní až za ním).
pub fn by_trust(df: &DataFrame, trust: &[&str]) -> Result<DataFrame> {
    let source = df.column("source")?.str()?;
    let rank: Vec<u32> = source
        .into_iter()
        .map(|s| trust.iter().position(|t| Some(*t) == s).unwrap_or(trust.len()) as u32)
        .collect();
    let mut with_rank = df.clone();
    with_rank.with_column(Column::new("_rank".into(), rank))?;
    let out = with_rank
        .lazy()
        .sort(["_rank"], SortMultipleOptions::default().with_maintain_order(true))
        .unique_stable(Some(cols(["athlete_id", "date"])), UniqueKeepStrategy::First)
        .drop(cols(["_rank"]))
        .collect()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vybere_duveryhodnejsi_zdroj() {
        let df = df!(
            "athlete_id" => [1i64, 1, 1],
            "source" => ["b", "a", "b"],
            "date" => ["2026-01-01", "2026-01-01", "2026-01-02"],
            "hrv_avg" => [40.0, 50.0, 60.0],
        )
        .unwrap();
        let out = by_trust(&df, &["a"]).unwrap();
        assert_eq!(out.height(), 2);
        let first = out.lazy().filter(col("date").eq(lit("2026-01-01"))).collect().unwrap();
        assert_eq!(first.column("hrv_avg").unwrap().f64().unwrap().get(0), Some(50.0));
    }
}
