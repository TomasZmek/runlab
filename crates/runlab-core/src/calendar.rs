//! Kalendář plán vs. skutečnost (#16): měsíc po týdnech, v každém dni položky plánu, aktivity,
//! závody a blokace (dovolená, služebka, nemoc). Aktivita se k položce plánu spáruje ručně
//! (`plan_entries.activity_id`) nebo automaticky podle data a typu.
use crate::{
    activities,
    manual::parse_date,
    runtime::Runtime,
    schema::{record_id, ACTIVITIES, CALENDAR_BLOCKS, DEFAULT_ATHLETE, PLAN_ENTRIES, RACES, SOURCE_MANUAL},
    web::{col_f64, col_str},
};
use anyhow::{bail, Result};
use chrono::{Datelike, Local, NaiveDate};
use polars::prelude::*;
use rand::{rngs::OsRng, RngCore};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Druhy blokací v kalendáři.
pub const BLOCK_KINDS: &[(&str, &str)] =
    &[("vacation", "dovolená"), ("travel", "služebka"), ("illness", "nemoc"), ("other", "jiné")];

// ---------- data ----------

#[derive(Clone, Debug, Default)]
pub struct Act {
    pub id: String,
    pub date: String,
    pub name: String,
    pub typ: String,
    pub km: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub id: String,
    pub date: String,
    pub text: String,
    pub status: String,
    pub activity_id: String,
}

/// Skupina typů aktivity, kterou položka plánu podle textu nejspíš myslí (výchozí je běh).
pub fn plan_kind(text: &str) -> &'static str {
    let t = text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if has(&["kolo", "cykl", "bike", "spinning"]) {
        "cycling"
    } else if has(&["plav", "bazén", "swim"]) {
        "swimming"
    } else if has(&["posil", "síla", "silov", "gym", "core"]) {
        "strength"
    } else if has(&["chůze", "procház", "turist", "hike"]) {
        "walking"
    } else if has(&["volno", "odpočin", "rest"]) {
        "rest"
    } else {
        "running"
    }
}

pub(crate) fn act_kind(typ: &str) -> &'static str {
    match typ {
        t if t.contains("running") => "running",
        t if t.contains("cycling") || t.contains("biking") => "cycling",
        t if t.contains("swim") => "swimming",
        t if t.contains("strength") => "strength",
        "walking" | "hiking" => "walking",
        _ => "other",
    }
}

/// Spárování plánu s aktivitami: ruční vazba má přednost, pak automaticky stejný den a stejná
/// skupina typu, každá aktivita nejvýš jednou. Vrací mapu id položky → (id aktivity, automaticky?).
pub fn pair(plans: &[Plan], acts: &[Act]) -> HashMap<String, (String, bool)> {
    let mut out = HashMap::new();
    let mut used: HashSet<String> = HashSet::new();
    for p in plans.iter().filter(|p| !p.activity_id.is_empty()) {
        used.insert(p.activity_id.clone());
        out.insert(p.id.clone(), (p.activity_id.clone(), false));
    }
    for p in plans.iter().filter(|p| p.activity_id.is_empty() && p.status != "skipped") {
        let kind = plan_kind(&p.text);
        if kind == "rest" {
            continue;
        }
        if let Some(a) = acts.iter().find(|a| a.date == p.date && !used.contains(&a.id) && act_kind(&a.typ) == kind) {
            used.insert(a.id.clone());
            out.insert(p.id.clone(), (a.id.clone(), true));
        }
    }
    out
}

pub(crate) fn load_acts(rt: &Runtime, from: &str, to: &str) -> Result<Vec<Act>> {
    let Some(df) = rt.store.read(&ACTIVITIES)? else { return Ok(vec![]) };
    let df = df.lazy().filter(col("date").gt_eq(lit(from)).and(col("date").lt_eq(lit(to)))).collect()?;
    let trust = rt.trust();
    let df = activities::dedupe(&df, &trust.iter().map(String::as_str).collect::<Vec<_>>())?;
    let df = df.lazy().sort(["start"], SortMultipleOptions::default()).collect()?;
    let (id, date, name, typ) = (col_str(&df, "id"), col_str(&df, "date"), col_str(&df, "name"), col_str(&df, "type"));
    let dist = col_f64(&df, "distance_m");
    Ok((0..df.height())
        .map(|i| Act { id: id[i].clone(), date: date[i].clone(), name: name[i].clone(), typ: typ[i].clone(), km: dist[i].map(|d| d / 1000.0) })
        .collect())
}

pub(crate) fn load_plans(rt: &Runtime, from: &str, to: &str) -> Result<Vec<Plan>> {
    let Some(df) = rt.store.read(&PLAN_ENTRIES)? else { return Ok(vec![]) };
    let df = df
        .lazy()
        .filter(col("date").gt_eq(lit(from)).and(col("date").lt_eq(lit(to))))
        .sort(["date"], SortMultipleOptions::default())
        .collect()?;
    let (id, date, text, st, aid) =
        (col_str(&df, "id"), col_str(&df, "date"), col_str(&df, "text"), col_str(&df, "status"), col_str(&df, "activity_id"));
    Ok((0..df.height())
        .map(|i| Plan { id: id[i].clone(), date: date[i].clone(), text: text[i].clone(), status: st[i].clone(), activity_id: aid[i].clone() })
        .collect())
}

/// (id, od, do, druh, poznámka, zdroj) blokací, které zasahují do rozsahu.
pub(crate) type Block = (String, String, String, String, String, String);

pub(crate) fn load_blocks(rt: &Runtime, from: &str, to: &str) -> Result<Vec<Block>> {
    let Some(df) = rt.store.read(&CALENDAR_BLOCKS)? else { return Ok(vec![]) };
    let df = df.lazy().filter(col("start_date").lt_eq(lit(to)).and(col("end_date").gt_eq(lit(from)))).collect()?;
    let c = |k| col_str(&df, k);
    let (id, s, e, k, n, src) = (c("id"), c("start_date"), c("end_date"), c("kind"), c("note"), c("source"));
    Ok((0..df.height()).map(|i| (id[i].clone(), s[i].clone(), e[i].clone(), k[i].clone(), n[i].clone(), src[i].clone())).collect())
}

/// Závody bez duplicit (#144): jeden na den. Když ho má víc zdrojů (Garmin, tabulka, ručně),
/// vyhrává zdroj, který je výš v pořadí důvěry; zdroje mimo pořadí jsou poslední.
pub fn races(rt: &Runtime) -> Result<Option<DataFrame>> {
    let Some(df) = rt.store.read(&RACES)? else { return Ok(None) };
    let trust = rt.trust();
    Ok(Some(dedupe_races(&df, &trust)?))
}

pub fn dedupe_races(df: &DataFrame, trust: &[String]) -> Result<DataFrame> {
    let (date, src, name) = (col_str(df, "date"), col_str(df, "source"), col_str(df, "name"));
    let rank = |s: &str| trust.iter().position(|t| t == s).unwrap_or(trust.len());
    let mut idx: Vec<usize> = (0..df.height()).collect();
    idx.sort_by(|a, b| date[*a].get(..10).cmp(&date[*b].get(..10)).then(rank(&src[*a]).cmp(&rank(&src[*b]))).then(name[*a].cmp(&name[*b])));
    let mut keep = vec![false; df.height()];
    let mut last: Option<&str> = None;
    for i in idx {
        let d = date[i].get(..10).unwrap_or(&date[i]);
        if last != Some(d) {
            keep[i] = true;
            last = Some(d);
        }
    }
    Ok(df.filter(&BooleanChunked::from_slice("keep".into(), &keep))?)
}

pub(crate) fn load_races(rt: &Runtime, from: &str, to: &str) -> Result<Vec<(String, String)>> {
    let Some(df) = races(rt)? else { return Ok(vec![]) };
    let df = df.lazy().filter(col("date").gt_eq(lit(from)).and(col("date").lt_eq(lit(to)))).collect()?;
    let (d, n) = (col_str(&df, "date"), col_str(&df, "name"));
    Ok((0..df.height()).map(|i| (d[i].clone(), n[i].clone())).collect())
}

pub fn block_row(f: &BTreeMap<String, String>) -> Result<DataFrame> {
    let g = |k: &str| f.get(k).map(|s| s.trim()).unwrap_or("");
    let (s, e) = (parse_date(g("start_date"))?, parse_date(g("end_date"))?);
    if e < s {
        bail!("konec blokace je před začátkem");
    }
    if (e - s).num_days() > 366 {
        bail!("blokace delší než rok");
    }
    let kind = g("kind");
    if !BLOCK_KINDS.iter().any(|(k, _)| *k == kind) {
        bail!("neznámý druh blokace");
    }
    let note = g("note");
    if note.chars().count() > 500 {
        bail!("poznámka je delší než 500 znaků");
    }
    let mut b = [0u8; 6];
    OsRng.fill_bytes(&mut b);
    let ext: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(df!(
        "id" => [record_id(SOURCE_MANUAL, &ext)], "athlete_id" => [DEFAULT_ATHLETE], "source" => [SOURCE_MANUAL],
        "external_id" => [ext], "start_date" => [s.to_string()], "end_date" => [e.to_string()],
        "kind" => [kind.to_string()], "note" => [(!note.is_empty()).then(|| note.to_string())]
    )?)
}

// ---------- měsíc ----------

pub(crate) fn month_start(s: Option<&str>) -> NaiveDate {
    s.and_then(|m| NaiveDate::parse_from_str(&format!("{m}-01"), "%Y-%m-%d").ok())
        .unwrap_or_else(|| Local::now().date_naive().with_day(1).unwrap())
}

pub(crate) fn add_months(d: NaiveDate, n: i32) -> NaiveDate {
    let m = d.year() * 12 + d.month0() as i32 + n;
    NaiveDate::from_ymd_opt(m.div_euclid(12), m.rem_euclid(12) as u32 + 1, 1).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(id: &str, date: &str, typ: &str) -> Act {
        Act { id: id.into(), date: date.into(), typ: typ.into(), ..Default::default() }
    }

    fn plan(id: &str, date: &str, text: &str) -> Plan {
        Plan { id: id.into(), date: date.into(), text: text.into(), status: "planned".into(), ..Default::default() }
    }

    #[test]
    fn druh_podle_textu() {
        assert_eq!(plan_kind("10 km volně"), "running");
        assert_eq!(plan_kind("Kolo 1:30 Z2"), "cycling");
        assert_eq!(plan_kind("Posilování core"), "strength");
        assert_eq!(plan_kind("Volno"), "rest");
        assert_eq!(plan_kind("Plavání 2 km"), "swimming");
    }

    #[test]
    fn parovani() {
        let acts = vec![
            act("g:1", "2026-01-05", "running"),
            act("g:2", "2026-01-05", "cycling"),
            act("g:3", "2026-01-06", "treadmill_running"),
            act("g:4", "2026-01-07", "running"),
        ];
        let mut manual = plan("p4", "2026-01-07", "kolo");
        manual.activity_id = "g:4".into(); // ruční vazba vyhrává i přes jiný druh
        let mut skipped = plan("p5", "2026-01-06", "běh");
        skipped.status = "skipped".into();
        let plans = vec![
            plan("p1", "2026-01-05", "8 km volně"),
            plan("p2", "2026-01-05", "kolo 1 h"),
            plan("p3", "2026-01-05", "6× rovinka"), // druhý běh téhož dne už nemá aktivitu
            manual,
            skipped,
            plan("p6", "2026-01-08", "volno"),
        ];
        let p = pair(&plans, &acts);
        assert_eq!(p.get("p1"), Some(&("g:1".to_string(), true)));
        assert_eq!(p.get("p2"), Some(&("g:2".to_string(), true)));
        assert_eq!(p.get("p3"), None);
        assert_eq!(p.get("p4"), Some(&("g:4".to_string(), false)));
        assert_eq!(p.get("p5"), None, "vynechané se nepáruje");
        assert_eq!(p.get("p6"), None);
    }

    #[test]
    fn mesice_a_blokace() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        assert_eq!(add_months(d, 1).to_string(), "2027-01-01");
        assert_eq!(add_months(d, -12).to_string(), "2025-12-01");
        assert_eq!(month_start(Some("2026-02")).to_string(), "2026-02-01");
        assert_eq!(month_start(Some("xx")).day(), 1);
        let f = |s: &str, e: &str, k: &str| {
            let m: BTreeMap<String, String> =
                [("start_date", s), ("end_date", e), ("kind", k)].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
            block_row(&m)
        };
        assert!(f("2026-07-01", "2026-07-14", "vacation").is_ok());
        assert!(f("2026-07-14", "2026-07-01", "vacation").is_err());
        assert!(f("2026-07-01", "2026-07-02", "party").is_err());
    }
}
