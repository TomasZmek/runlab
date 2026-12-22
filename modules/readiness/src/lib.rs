//! Modul `readiness` (#25): zátěž a regenerace.
//!
//! Jen pohled nad aktivitami, denním zdravím a plánem. Zátěž aktivity je TRIMP podle Banistera
//! z průměrného tepu (klidový tep z `health_daily`, maximální z laktátového testu platného v den
//! aktivity, jinak z profilu nebo nejvyšší naměřený, viz `runlab_core::zones::Timeline`);
//! aktivita bez tepu se počítá podle délky jako lehká. Akutní zátěž = průměr 7 dní, chronická = 28 dní,
//! jejich poměr (ACWR) ukazuje, jestli zátěž neroste příliš rychle. Regeneraci ukazují 7denní průměry
//! HRV, klidového tepu a spánku proti 28dennímu základu.
use anyhow::Result;
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Json, Response},
    routing::get,
    Router,
};
use chrono::{Duration, Local, NaiveDate};
use runlab_core::{
    health::by_trust,
    module::{Capability, Card, Manifest, Module, NavEntry},
    runtime::Runtime,
    schema::{ACTIVITIES, HEALTH_DAILY, PLAN_ENTRIES},
    web::{col_f64, col_str},
    zones::Timeline,
};
use serde::Serialize;
use std::{collections::BTreeMap, sync::Arc};

pub const ID: &str = "readiness";

static MANIFEST: Manifest = Manifest {
    id: ID,
    name: "Zátěž a regenerace",
    description: "Akutní a chronická zátěž (TRIMP z tepu), HRV, klidový tep, spánek a body battery proti plánu na dnešek a zítřek.",
    version: 1,
    capabilities: &[Capability::View],
    config: &[],
    permissions: &["readiness:read"],
    nav: &[NavEntry { label: "Regenerace", path: "" }],
    default_enabled: true,
};

/// Kolik dní zpět ukazují grafy.
pub const DAYS: i64 = 42;

fn date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()
}

/// TRIMP (Banister): minuty × HRR × 0,64·e^(1,92·HRR). Bez tepu lehká zátěž podle délky (HRR 0,5).
pub fn trimp(duration_s: f64, avg_hr: Option<f64>, rest: f64, max: f64) -> f64 {
    let hrr = match avg_hr {
        Some(hr) if max > rest + 20.0 => ((hr - rest) / (max - rest)).clamp(0.0, 1.0),
        _ => 0.5,
    };
    duration_s / 60.0 * hrr * 0.64 * (1.92 * hrr).exp()
}

/// Aktivita pro výpočet zátěže: datum, délka v sekundách, průměrný tep.
pub type Act = (NaiveDate, f64, Option<f64>);

/// Denní zátěž: datum → součet TRIMP; `max` dává max. tep platný v den aktivity.
pub fn daily_load(acts: &[Act], rest: f64, max: impl Fn(NaiveDate) -> f64) -> BTreeMap<NaiveDate, f64> {
    let mut out = BTreeMap::new();
    for (d, dur, hr) in acts {
        *out.entry(*d).or_insert(0.0) += trimp(*dur, *hr, rest, max(*d));
    }
    out
}

/// Průměrná denní zátěž za `days` dní končících dnem `end` (dny bez tréninku = 0).
pub fn avg_load(load: &BTreeMap<NaiveDate, f64>, end: NaiveDate, days: i64) -> f64 {
    load.range(end - Duration::days(days - 1)..=end).map(|(_, v)| v).sum::<f64>() / days as f64
}

/// Poměr akutní/chronické zátěže; `None`, dokud chronická zátěž skoro není.
pub fn acwr(load: &BTreeMap<NaiveDate, f64>, end: NaiveDate) -> Option<f64> {
    let chronic = avg_load(load, end, 28);
    (chronic > 5.0).then(|| avg_load(load, end, 7) / chronic)
}

pub fn acwr_label(v: f64) -> (&'static str, &'static str) {
    match v {
        v if v < 0.8 => ("nízká – zátěž klesá", "mut"),
        v if v <= 1.3 => ("v pořádku", "ok"),
        v if v <= 1.5 => ("zvýšená – zátěž roste rychle", "err"),
        _ => ("vysoká – riziko přetížení", "err"),
    }
}

/// Průměr hodnot za `days` dní končících dnem `end` (chybějící dny se vynechají).
pub fn avg(series: &BTreeMap<NaiveDate, f64>, end: NaiveDate, days: i64) -> Option<f64> {
    let v: Vec<f64> = series.range(end - Duration::days(days - 1)..=end).map(|(_, v)| *v).collect();
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

/// Denní zdraví: sloupec → (datum → hodnota), jeden zdroj na den podle pořadí důvěry.
pub fn health(rt: &Runtime) -> Result<BTreeMap<&'static str, BTreeMap<NaiveDate, f64>>> {
    let mut out: BTreeMap<&'static str, BTreeMap<NaiveDate, f64>> = BTreeMap::new();
    let Some(df) = rt.store.read(&HEALTH_DAILY)? else { return Ok(out) };
    let trust = rt.trust();
    let df = by_trust(&df, &trust.iter().map(String::as_str).collect::<Vec<_>>())?;
    let dates: Vec<Option<NaiveDate>> = col_str(&df, "date").iter().map(|d| date(d)).collect();
    for c in ["hrv_avg", "rhr", "sleep_s", "sleep_score", "bb_max", "bb_min"] {
        let m = out.entry(c).or_default();
        for (d, v) in dates.iter().zip(col_f64(&df, c)) {
            if let (Some(d), Some(v)) = (d, v) {
                m.insert(*d, v);
            }
        }
    }
    Ok(out)
}

fn activities(rt: &Runtime) -> Result<Vec<Act>> {
    let Some(df) = rt.store.read(&ACTIVITIES)? else { return Ok(vec![]) };
    let (d, dur, hr) = (col_str(&df, "date"), col_f64(&df, "duration_s"), col_f64(&df, "avg_hr"));
    Ok((0..df.height()).filter_map(|i| Some((date(&d[i])?, dur[i].filter(|v| *v > 0.0)?, hr[i].filter(|v| *v > 30.0)))).collect())
}

fn plan_text(rt: &Runtime, day: NaiveDate) -> Vec<String> {
    let Ok(Some(df)) = rt.store.read(&PLAN_ENTRIES) else { return vec![] };
    let key = day.to_string();
    col_str(&df, "date").iter().zip(col_str(&df, "text")).filter(|(d, t)| d.starts_with(&key) && !t.is_empty()).map(|(_, t)| t).collect()
}

/// Stav k danému dni: vše, co ukazuje stránka i karta na přehledu.
pub struct Status {
    pub acute: f64,
    pub chronic: f64,
    pub acwr: Option<f64>,
    pub hrv: (Option<f64>, Option<f64>),
    pub rhr: (Option<f64>, Option<f64>),
    pub sleep_h: (Option<f64>, Option<f64>),
    pub load: BTreeMap<NaiveDate, f64>,
    pub health: BTreeMap<&'static str, BTreeMap<NaiveDate, f64>>,
    pub rest: f64,
    /// Max. tep platný dnes a jeho původ.
    pub max: (f64, String),
}

pub fn status(rt: &Runtime, today: NaiveDate) -> Result<Status> {
    let h = health(rt)?;
    let acts = activities(rt)?;
    let rhr = h.get("rhr").cloned().unwrap_or_default();
    let rest = avg(&rhr, today, 28).unwrap_or(55.0);
    let tl = Timeline::load(rt);
    let load = daily_load(&acts, rest, |d| tl.max_hr(&d.to_string()).0);
    let max = tl.max_hr(&today.to_string());
    let pair = |k: &str, scale: f64| {
        let s = h.get(k).cloned().unwrap_or_default();
        (avg(&s, today, 7).map(|v| v * scale), avg(&s, today, 28).map(|v| v * scale))
    };
    Ok(Status {
        acute: avg_load(&load, today, 7),
        chronic: avg_load(&load, today, 28),
        acwr: acwr(&load, today),
        hrv: pair("hrv_avg", 1.0),
        rhr: pair("rhr", 1.0),
        sleep_h: pair("sleep_s", 1.0 / 3600.0),
        load,
        health: h,
        rest,
        max,
    })
}

/// Krátké doporučení z regenerace: HRV pod základem o víc než 10 % nebo klidový tep o 3+ tepy výš.
pub fn advice(s: &Status) -> Option<&'static str> {
    let hrv_low = matches!(s.hrv, (Some(a), Some(b)) if b > 0.0 && a < b * 0.9);
    let rhr_up = matches!(s.rhr, (Some(a), Some(b)) if a >= b + 3.0);
    let overload = s.acwr.is_some_and(|v| v > 1.5);
    match (hrv_low || rhr_up, overload) {
        (true, true) => Some("Regenerace zaostává a zátěž roste rychle: zvaž lehčí den nebo volno a domluv se s trenérkou."),
        (true, false) => Some("Regenerace zaostává (HRV nebo klidový tep): dnešní trénink spíš lehčeji."),
        (false, true) => Some("Zátěž roste rychle; regenerace zatím drží, hlídej spánek a lehké dny."),
        _ => None,
    }
}

#[derive(Serialize)]
pub struct Metric {
    pub key: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
    pub week: Option<f64>,
    pub base: Option<f64>,
    pub higher_better: bool,
}

#[derive(Serialize)]
pub struct DayData {
    pub date: String,
    pub load: f64,
    pub acwr: Option<f64>,
    pub hrv: Option<f64>,
    pub rhr: Option<f64>,
    pub body_battery: Option<f64>,
    pub sleep_h: Option<f64>,
}

/// Data stránky pro webovou aplikaci (`GET /m/readiness/data`).
#[derive(Serialize)]
pub struct Data {
    pub acwr: Option<f64>,
    pub acwr_label: Option<&'static str>,
    /// `ok`, `warn`, `bad`, `muted`.
    pub tone: &'static str,
    pub acute: f64,
    pub chronic: f64,
    pub advice: Option<&'static str>,
    pub plan_today: Vec<String>,
    pub plan_tomorrow: Vec<String>,
    pub metrics: Vec<Metric>,
    pub days: Vec<DayData>,
    pub rest_hr: f64,
    pub max_hr: f64,
    /// Odkud je max. tep (např. „laktátový test od 2026-10-01“).
    pub max_hr_source: String,
}

pub fn data(rt: &Runtime, today: NaiveDate) -> Result<Data> {
    let s = status(rt, today)?;
    let tone = match s.acwr {
        None => "muted",
        Some(v) if v < 0.8 => "muted",
        Some(v) if v <= 1.3 => "ok",
        Some(v) if v <= 1.5 => "warn",
        Some(_) => "bad",
    };
    let m = |key, label, unit, (week, base): (Option<f64>, Option<f64>), higher_better| Metric { key, label, unit, week, base, higher_better };
    let series = |k: &str, d: &NaiveDate| s.health.get(k).and_then(|m| m.get(d).copied());
    let days = (0..DAYS)
        .rev()
        .map(|i| today - Duration::days(i))
        .map(|d| DayData {
            date: d.to_string(),
            load: s.load.get(&d).copied().unwrap_or(0.0).round(),
            acwr: acwr(&s.load, d).map(|v| (v * 100.0).round() / 100.0),
            hrv: series("hrv_avg", &d),
            rhr: series("rhr", &d),
            body_battery: series("bb_max", &d),
            sleep_h: series("sleep_s", &d).map(|v| (v / 360.0).round() / 10.0),
        })
        .collect();
    Ok(Data {
        acwr: s.acwr,
        acwr_label: s.acwr.map(|v| acwr_label(v).0),
        tone,
        acute: s.acute,
        chronic: s.chronic,
        advice: advice(&s),
        plan_today: plan_text(rt, today),
        plan_tomorrow: plan_text(rt, today + Duration::days(1)),
        metrics: vec![
            m("hrv", "HRV", "ms", s.hrv, true),
            m("rhr", "Klidový tep", "tepů/min", s.rhr, false),
            m("sleep", "Spánek", "h", s.sleep_h, true),
        ],
        days,
        rest_hr: s.rest,
        max_hr: s.max.0,
        max_hr_source: s.max.1,
    })
}

async fn data_route(State(rt): State<Arc<Runtime>>) -> Response {
    match data(&rt, Local::now().date_naive()) {
        Ok(d) => Json(d).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

pub struct Readiness;

impl Module for Readiness {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn router(&self, rt: Arc<Runtime>) -> Option<Router> {
        Some(Router::new().route("/data", get(data_route)).with_state(rt))
    }

    fn cards(&self, rt: &Runtime) -> Vec<Card> {
        let Ok(s) = status(rt, Local::now().date_naive()) else { return vec![] };
        let Some(v) = s.acwr else { return vec![] };
        let (txt, cls) = acwr_label(v);
        let tone = match cls {
            "ok" => "ok",
            "err" => "bad",
            _ => "",
        };
        vec![Card {
            module: "",
            title: "Poměr zátěže 7/28 dní".into(),
            value: format!("{v:.2}").replace('.', ","),
            unit: String::new(),
            note: advice(&s).map_or_else(|| txt.to_string(), |a| format!("{txt}. {a}")),
            tone,
            href: "/m/readiness".into(),
            permission: Some("readiness:read"),
        }]
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use polars::prelude::*;
    use runlab_core::store::Store;

    fn d(day: i64) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 3, 1).unwrap() + Duration::days(day)
    }

    #[test]
    fn trimp_z_tepu() {
        // hodina na 75 % HRR: 60 × 0,75 × 0,64 × e^1,44 ≈ 121,6
        let t = trimp(3600.0, Some(50.0 + 0.75 * 140.0), 50.0, 190.0);
        assert!((t - 121.6).abs() < 0.1, "{t}");
        assert!(trimp(3600.0, None, 50.0, 190.0) < t, "bez tepu jako lehká");
        assert_eq!(trimp(3600.0, Some(40.0), 50.0, 190.0), 0.0, "tep pod klidovým = 0");
    }

    #[test]
    fn pomer_zateze() {
        // 4 týdny po 50 denně, poslední týden 100 denně
        let mut load = BTreeMap::new();
        for i in 0..28 {
            load.insert(d(i), if i >= 21 { 100.0 } else { 50.0 });
        }
        assert_eq!(avg_load(&load, d(27), 7), 100.0);
        assert!((avg_load(&load, d(27), 28) - 62.5).abs() < 1e-9);
        assert!((acwr(&load, d(27)).unwrap() - 1.6).abs() < 1e-9);
        assert_eq!(acwr_label(1.6).0, "vysoká – riziko přetížení");
        assert_eq!(acwr(&BTreeMap::new(), d(27)), None);
    }

    #[test]
    fn doporuceni() {
        let mut s = Status {
            acute: 0.0,
            chronic: 0.0,
            acwr: Some(1.0),
            hrv: (Some(50.0), Some(60.0)),
            rhr: (Some(50.0), Some(50.0)),
            sleep_h: (None, None),
            load: BTreeMap::new(),
            health: BTreeMap::new(),
            rest: 50.0,
            max: (190.0, String::new()),
        };
        assert!(advice(&s).unwrap().starts_with("Regenerace zaostává (HRV"));
        s.hrv = (Some(58.0), Some(60.0));
        assert_eq!(advice(&s), None);
        s.acwr = Some(1.7);
        assert!(advice(&s).unwrap().starts_with("Zátěž roste"));
    }

    #[test]
    fn stav_z_tabulek() {
        let dir = std::env::temp_dir().join(format!("runlab-readiness-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rt = Runtime::with_env(Store::open(&dir).unwrap(), vec![Arc::new(Readiness)], Box::new(|_| None)).unwrap();
        let today = d(40);
        let dates: Vec<String> = (0..30).map(|i| (today - Duration::days(i)).to_string()).collect();
        let n = dates.len();
        rt.store
            .upsert(
                &HEALTH_DAILY,
                df!("athlete_id" => vec![1i64; n], "source" => vec!["garmin-bridge"; n], "date" => dates.clone(),
                    "hrv_avg" => (0..n).map(|i| if i < 7 { 40.0 } else { 60.0 }).collect::<Vec<f64>>(),
                    "rhr" => vec![50.0; n], "sleep_s" => vec![7.5 * 3600.0; n])
                .unwrap(),
            )
            .unwrap();
        rt.store
            .upsert(
                &ACTIVITIES,
                df!("id" => (0..n).map(|i| format!("a{i}")).collect::<Vec<_>>(), "athlete_id" => vec![1i64; n],
                    "source" => vec!["manual"; n], "date" => dates, "type" => vec!["running"; n],
                    "duration_s" => vec![3600.0; n], "avg_hr" => vec![Some(150.0); n], "max_hr" => vec![Some(185.0); n])
                .unwrap(),
            )
            .unwrap();
        let s = status(&rt, today).unwrap();
        let d = data(&rt, today).unwrap();
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!((d.tone, d.days.len()), ("ok", DAYS as usize));
        assert_eq!(d.days.last().unwrap().date, today.to_string());
        assert_eq!(d.metrics[0].week, Some(40.0));
        assert_eq!(s.rest, 50.0);
        assert_eq!(s.max, (185.0, "nejvyšší naměřený".to_string()), "bez testu a profilu");
        assert!((s.acwr.unwrap() - 1.0).abs() < 1e-9, "stejná zátěž každý den");
        assert_eq!(s.hrv.0, Some(40.0));
        assert!(s.hrv.1.unwrap() < 60.0 && s.hrv.1.unwrap() > 40.0);
        assert_eq!(s.sleep_h.0, Some(7.5));
        assert!(advice(&s).unwrap().starts_with("Regenerace zaostává (HRV"));
    }

    #[test]
    fn max_tep_z_testu_podle_dne() {
        let dir = std::env::temp_dir().join(format!("runlab-readiness-lt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rt = Runtime::with_env(Store::open(&dir).unwrap(), vec![Arc::new(Readiness)], Box::new(|_| None)).unwrap();
        let dates: Vec<String> = (0..10).map(|i| d(i).to_string()).collect();
        let n = dates.len();
        rt.store
            .upsert(
                &ACTIVITIES,
                df!("id" => (0..n).map(|i| format!("a{i}")).collect::<Vec<_>>(), "athlete_id" => vec![1i64; n],
                    "source" => vec!["manual"; n], "date" => dates, "type" => vec!["running"; n],
                    "duration_s" => vec![3600.0; n], "avg_hr" => vec![Some(150.0); n], "max_hr" => vec![Some(180.0); n])
                .unwrap(),
            )
            .unwrap();
        let z = runlab_core::zones::ZoneSet { from: [110.0, 130.0, 145.0, 160.0, 170.0], max: Some(195.0), ..Default::default() };
        runlab_core::zones::save(&rt, &d(5).to_string(), &z).unwrap();
        let s = status(&rt, d(9)).unwrap();
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(s.max, (195.0, format!("laktátový test od {}", d(5))));
        assert!(s.load[&d(6)] < s.load[&d(4)], "po testu vyšší max. tep → stejný tep je menší zátěž");
        assert_eq!(s.load[&d(4)], s.load[&d(0)], "před testem naměřené maximum");
    }
}
