//! Modul `progress` (#24): vývoj výkonnosti.
//!
//! Jen pohled nad aktivitami a profilem. Ukazuje predikce závodních časů z Garminu (`pred_*` v profilu,
//! s historií) vedle osobních rekordů a temp z dotazníku trenérky, VO2max z aktivit, tempo běhů
//! v aerobním pásmu tepu (70–80 % maxima) po měsících, měsíční objem a dlouhé běhy.
use anyhow::Result;
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Json, Response},
    routing::get,
    Router,
};
use chrono::{Datelike, Duration, Local, NaiveDate};
use polars::prelude::*;
use runlab_core::{
    detail::line_svg_axis,
    module::{Capability, Card, Manifest, Module, NavEntry, Widget},
    runtime::Runtime,
    schema::{ACTIVITIES, PROFILE},
    web::{bars_svg_titled, col_f64, col_str, esc, hms},
};
use serde::Serialize;
use std::{collections::BTreeMap, sync::Arc};

pub const ID: &str = "progress";

static MANIFEST: Manifest = Manifest {
    id: ID,
    name: "Vývoj výkonnosti",
    description: "Predikce časů (Garmin a dotazník), VO2max, tempo na stejném tepu, měsíční objem a dlouhé běhy.",
    version: 1,
    capabilities: &[Capability::View],
    config: &[],
    permissions: &["progress:read"],
    nav: &[NavEntry { label: "Výkonnost", path: "" }],
    default_enabled: true,
};

const RUN_TYPES: &[&str] = &["running", "trail_running", "treadmill_running", "track_running"];
/// Od kolika km je běh dlouhý.
pub const LONG_KM: f64 = 15.0;
/// Kolik měsíců zpět ukazují přehledy.
pub const MONTHS: usize = 12;

/// Vzdálenosti predikcí: klíč Garminu v profilu, klíč PB a tempa z dotazníku, popisek.
const DISTANCES: &[(&str, &str, &str, &str)] = &[
    ("pred_5k", "pb_5-km", "pace_t5", "5 km"),
    ("pred_10k", "pb_10-km", "pace_t10", "10 km"),
    ("pred_half", "pb_pulmaraton", "pace_thalf", "půlmaraton"),
    ("pred_marathon", "pb_maraton", "pace_tmar", "maraton"),
];

#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub date: NaiveDate,
    pub distance_m: f64,
    pub duration_s: f64,
    pub avg_hr: Option<f64>,
    pub vo2max: Option<f64>,
}

fn date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()
}

/// Běhy s délkou i časem a nejvyšší naměřený tep (ze všech aktivit).
pub fn runs(rt: &Runtime) -> Result<(Vec<Run>, f64)> {
    let Some(df) = rt.store.read(&ACTIVITIES)? else { return Ok((vec![], 0.0)) };
    let (d, ty) = (col_str(&df, "date"), col_str(&df, "type"));
    let (dist, dur, hr, mx, vo2) =
        (col_f64(&df, "distance_m"), col_f64(&df, "duration_s"), col_f64(&df, "avg_hr"), col_f64(&df, "max_hr"), col_f64(&df, "vo2max"));
    let measured_max = mx.iter().flatten().cloned().filter(|v| *v < 230.0).fold(0.0, f64::max);
    let mut out: Vec<Run> = (0..df.height())
        .filter(|i| RUN_TYPES.contains(&ty[*i].as_str()))
        .filter_map(|i| {
            Some(Run {
                date: date(&d[i])?,
                distance_m: dist[i].filter(|v| *v > 0.0)?,
                duration_s: dur[i].filter(|v| *v > 0.0)?,
                avg_hr: hr[i].filter(|v| *v > 30.0),
                vo2max: vo2[i].filter(|v| *v > 10.0),
            })
        })
        .collect();
    out.sort_by_key(|r| r.date);
    Ok((out, measured_max))
}

/// Historie profilu: klíč → [(platnost od, hodnota)] vzestupně; řetězce bez uvozovek.
pub fn profile_history(rt: &Runtime) -> BTreeMap<String, Vec<(NaiveDate, String)>> {
    let mut out: BTreeMap<String, Vec<(NaiveDate, String)>> = BTreeMap::new();
    let Ok(Some(df)) = rt.store.read(&PROFILE) else { return out };
    let Ok(df) = df.lazy().sort(["valid_from"], Default::default()).collect() else { return out };
    for ((k, from), v) in col_str(&df, "key").into_iter().zip(col_str(&df, "valid_from")).zip(col_str(&df, "value_json")) {
        let Some(from) = date(&from) else { continue };
        let t = v.trim();
        let v = if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') { t[1..t.len() - 1].to_string() } else { t.to_string() };
        out.entry(k).or_default().push((from, v));
    }
    out
}

fn latest<'a>(h: &'a BTreeMap<String, Vec<(NaiveDate, String)>>, k: &str) -> Option<&'a str> {
    h.get(k)?.last().map(|(_, v)| v.as_str())
}

/// Měsíce od nejstaršího po aktuální (`YYYY-MM`).
pub fn months_back(today: NaiveDate, n: usize) -> Vec<String> {
    let (mut y, mut m) = (today.year(), today.month() as i32);
    let mut out = vec![];
    for _ in 0..n {
        out.push(format!("{y}-{m:02}"));
        m -= 1;
        if m == 0 {
            m = 12;
            y -= 1;
        }
    }
    out.reverse();
    out
}

fn month_of(d: NaiveDate) -> String {
    format!("{}-{:02}", d.year(), d.month())
}

/// Po měsících: km, počet dlouhých běhů, nejdelší běh v km.
pub fn monthly_volume(runs: &[Run], months: &[String]) -> Vec<(f64, usize, f64)> {
    months
        .iter()
        .map(|m| {
            let rs: Vec<&Run> = runs.iter().filter(|r| &month_of(r.date) == m).collect();
            let km: f64 = rs.iter().map(|r| r.distance_m / 1000.0).sum();
            let long = rs.iter().filter(|r| r.distance_m / 1000.0 >= LONG_KM).count();
            let max = rs.iter().map(|r| r.distance_m / 1000.0).fold(0.0, f64::max);
            (km, long, max)
        })
        .collect()
}

/// Aerobní pásmo tepu: 70–80 % maxima.
pub fn aerobic_band(max_hr: f64) -> (f64, f64) {
    (0.7 * max_hr, 0.8 * max_hr)
}

/// Průměrné tempo (s/km, vážené vzdáleností) běhů v pásmu tepu po měsících; `None` bez takových běhů.
pub fn pace_at_hr(runs: &[Run], months: &[String], band: (f64, f64)) -> Vec<Option<f64>> {
    months
        .iter()
        .map(|m| {
            let (dist, time) = runs
                .iter()
                .filter(|r| &month_of(r.date) == m && r.avg_hr.is_some_and(|h| h >= band.0 && h <= band.1))
                .fold((0.0, 0.0), |(d, t), r| (d + r.distance_m, t + r.duration_s));
            (dist > 0.0).then(|| time / (dist / 1000.0))
        })
        .collect()
}

pub fn pace_str(sec_per_km: f64) -> String {
    let s = sec_per_km.round() as i64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Poslední známý VO2max ke dni (z aktivit).
pub fn vo2_at(runs: &[Run], day: NaiveDate) -> Option<f64> {
    runs.iter().rev().find(|r| r.date <= day && r.vo2max.is_some()).and_then(|r| r.vo2max)
}

fn predictions_table(h: &BTreeMap<String, Vec<(NaiveDate, String)>>, today: NaiveDate) -> String {
    let mut b = String::from(
        "<table><tr><th class=\"l\">Vzdálenost</th><th>Predikce Garminu</th><th>před 3 měsíci</th><th>Osobní rekord (dotazník)</th><th>Tempo od trenérky</th></tr>",
    );
    let ago = today - Duration::days(91);
    for (pred, pb, pace, label) in DISTANCES {
        let hist = h.get(*pred);
        let now = hist.and_then(|v| v.last()).and_then(|(_, s)| s.parse::<f64>().ok());
        let then = hist.and_then(|v| v.iter().rev().find(|(d, _)| *d <= ago)).and_then(|(_, s)| s.parse::<f64>().ok());
        let pb_v = h.get(*pb).and_then(|v| v.last()).map(|(_, s)| s.as_str()).unwrap_or("");
        // PB z dotazníku je JSON objekt {"time": …}; vytáhne se čas, jinak se ukáže, co je
        let pb_time = pb_v.split("\"time\":").nth(1).map(|s| s.trim().trim_start_matches('"').split('"').next().unwrap_or("").to_string());
        let pb_txt = pb_time.unwrap_or_else(|| pb_v.to_string());
        let trend = match (now, then) {
            (Some(a), Some(b)) => {
                let d = a - b;
                let cls = if d <= 0.0 { "ok" } else { "err" };
                format!("{} <span class=\"{cls}\">({}{})</span>", hms(Some(b)), if d <= 0.0 { "−" } else { "+" }, hms(Some(d.abs())))
            }
            _ => "–".into(),
        };
        b += &format!(
            "<tr><td class=\"l\">{label}</td><td><b>{}</b></td><td>{trend}</td><td>{}</td><td>{}</td></tr>",
            now.map(|s| hms(Some(s))).unwrap_or_else(|| "–".into()),
            if pb_txt.is_empty() { "–".into() } else { esc(&pb_txt) },
            latest(h, pace).map(|p| format!("{} /km", esc(p))).unwrap_or_else(|| "–".into())
        );
    }
    b + "</table>"
}

#[derive(Serialize)]
pub struct Prediction {
    pub label: &'static str,
    pub now_s: Option<f64>,
    /// Predikce před 3 měsíci.
    pub then_s: Option<f64>,
    /// Osobní rekord z dotazníku (text, jak ho trenérka zapsala).
    pub pb: Option<String>,
    /// Tempo od trenérky (text min/km).
    pub coach_pace: Option<String>,
    /// Historie predikce: (datum, sekundy).
    pub history: Vec<(String, f64)>,
}

#[derive(Serialize)]
pub struct Month {
    pub month: String,
    pub km: f64,
    pub long_runs: usize,
    pub longest_km: f64,
    /// Průměrné tempo (s/km) běhů v aerobním pásmu tepu.
    pub aerobic_pace: Option<f64>,
}

/// Data stránky pro webovou aplikaci (`GET /m/progress/data`).
#[derive(Serialize)]
pub struct Data {
    pub predictions: Vec<Prediction>,
    pub vo2max: Option<f64>,
    pub vo2max_3m: Option<f64>,
    /// VO2max z běhů za poslední rok: (datum, hodnota).
    pub vo2_history: Vec<(String, f64)>,
    pub aerobic_band: (f64, f64),
    pub max_hr: f64,
    pub long_km: f64,
    pub months: Vec<Month>,
}

pub fn data(rt: &Runtime, today: NaiveDate) -> Result<Data> {
    let (runs, measured_max) = runs(rt)?;
    let h = profile_history(rt);
    let max_hr = latest(&h, "max_hr").and_then(|v| v.parse::<f64>().ok()).filter(|v| *v > 100.0).unwrap_or(if measured_max > 100.0 {
        measured_max
    } else {
        190.0
    });
    let ago = today - Duration::days(91);
    let num = |s: &str| s.parse::<f64>().ok();
    let predictions = DISTANCES
        .iter()
        .map(|(pred, pb, pace, label)| {
            let hist = h.get(*pred).cloned().unwrap_or_default();
            let pb_v = h.get(*pb).and_then(|v| v.last()).map(|(_, s)| s.clone()).unwrap_or_default();
            let pb_time = pb_v.split("\"time\":").nth(1).map(|s| s.trim().trim_start_matches('"').split('"').next().unwrap_or("").to_string());
            Prediction {
                label,
                now_s: hist.last().and_then(|(_, s)| num(s)),
                then_s: hist.iter().rev().find(|(d, _)| *d <= ago).and_then(|(_, s)| num(s)),
                pb: Some(pb_time.unwrap_or(pb_v)).filter(|s| !s.is_empty()),
                coach_pace: latest(&h, pace).map(str::to_string),
                history: hist.iter().filter_map(|(d, s)| Some((d.to_string(), num(s)?))).collect(),
            }
        })
        .collect();
    let year_ago = today - Duration::days(365);
    let months = months_back(today, MONTHS);
    let band = aerobic_band(max_hr);
    let paces = pace_at_hr(&runs, &months, band);
    let vol = monthly_volume(&runs, &months);
    Ok(Data {
        predictions,
        vo2max: vo2_at(&runs, today),
        vo2max_3m: vo2_at(&runs, ago),
        vo2_history: runs.iter().filter(|r| r.date >= year_ago).filter_map(|r| Some((r.date.to_string(), r.vo2max?))).collect(),
        aerobic_band: band,
        max_hr,
        long_km: LONG_KM,
        months: months
            .iter()
            .zip(vol)
            .zip(paces)
            .map(|((m, (km, long_runs, longest_km)), aerobic_pace)| Month { month: m.clone(), km, long_runs, longest_km, aerobic_pace })
            .collect(),
    })
}

async fn data_route(State(rt): State<Arc<Runtime>>) -> Response {
    match data(&rt, Local::now().date_naive()) {
        Ok(d) => Json(d).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

async fn page(State(rt): State<Arc<Runtime>>) -> Response {
    let (runs, measured_max) = match runs(&rt) {
        Ok(r) => r,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("Data nejdou načíst: {e}")).into_response(),
    };
    let today = Local::now().date_naive();
    let h = profile_history(&rt);
    let max_hr = latest(&h, "max_hr").and_then(|v| v.parse::<f64>().ok()).filter(|v| *v > 100.0).unwrap_or(if measured_max > 100.0 {
        measured_max
    } else {
        190.0
    });
    let months = months_back(today, MONTHS);
    let mut b = String::from("<h2>Vývoj výkonnosti</h2><h3>Predikce časů</h3>");
    b += &predictions_table(&h, today);
    if let Some(half) = h.get("pred_half").filter(|v| v.len() >= 2) {
        let first = half[0].0;
        let x: Vec<f64> = half.iter().map(|(d, _)| (*d - first).num_days() as f64).collect();
        let y: Vec<Option<f64>> = half.iter().map(|(_, s)| s.parse::<f64>().ok()).collect();
        let axis = format!("{} – {}", first.format("%-d. %-m. %Y"), half[half.len() - 1].0.format("%-d. %-m. %Y"));
        b += &line_svg_axis(&x, &y, "Predikce půlmaratonu", |v| hms(Some(v)), true, &axis);
    }
    if !h.contains_key("pred_5k") {
        b += "<p class=\"mut\">Predikce stahuje modul Garmin (job „predikce“, jednou za 6 hodin).</p>";
    }

    b += "<h3>VO2max</h3>";
    let year_ago = today - Duration::days(365);
    let vo2: Vec<&Run> = runs.iter().filter(|r| r.date >= year_ago && r.vo2max.is_some()).collect();
    match (vo2_at(&runs, today), vo2_at(&runs, today - Duration::days(91))) {
        (Some(now), then) => {
            b += &format!("<p>Aktuálně <b>{now:.0}</b>");
            if let Some(t) = then {
                b += &format!(" (před 3 měsíci {t:.0})");
            }
            b += ".</p>";
            let x: Vec<f64> = vo2.iter().map(|r| (r.date - year_ago).num_days() as f64).collect();
            let y: Vec<Option<f64>> = vo2.iter().map(|r| r.vo2max).collect();
            b += &line_svg_axis(
                &x,
                &y,
                "VO2max z běhů",
                |v| format!("{v:.0}"),
                false,
                &format!("{} – {}", year_ago.format("%-m/%Y"), today.format("%-m/%Y")),
            );
        }
        _ => b += "<p class=\"mut\">Zatím žádný VO2max; Garmin ho dává u běhů s tepem a GPS.</p>",
    }

    let band = aerobic_band(max_hr);
    b += &format!("<h3>Tempo na stejném tepu ({:.0}–{:.0} tepů/min)</h3>", band.0, band.1);
    let paces = pace_at_hr(&runs, &months, band);
    if paces.iter().filter(|p| p.is_some()).count() >= 2 {
        let x: Vec<f64> = (0..months.len()).map(|i| i as f64).collect();
        b += &line_svg_axis(
            &x,
            &paces,
            "Průměrné tempo běhů v aerobním pásmu",
            pace_str,
            true,
            &format!("{} – {}", months[0], months[months.len() - 1]),
        );
        b += "<p class=\"mut\">Rychlejší tempo při stejném tepu = lepší aerobní kondice. Pásmo je 70–80 % maximálního tepu.</p>";
    } else {
        b += "<p class=\"mut\">Na trend je zatím málo běhů s průměrným tepem v pásmu.</p>";
    }

    b += "<h3>Objem a dlouhé běhy</h3>";
    let vol = monthly_volume(&runs, &months);
    let vals: Vec<Option<f64>> = vol.iter().map(|(km, _, _)| Some(km.round())).collect();
    b += &bars_svg_titled(&months, &vals, "Kilometry po měsících");
    b += &format!("<table><tr><th class=\"l\">Měsíc</th><th>km</th><th>běhy od {LONG_KM:.0} km</th><th>nejdelší</th></tr>");
    for (m, (km, long, max)) in months.iter().zip(&vol).rev() {
        b += &format!(
            "<tr><td class=\"l\">{m}</td><td>{km:.0}</td><td>{long}</td><td>{}</td></tr>",
            if *max > 0.0 { format!("{max:.1} km") } else { "–".into() }
        );
    }
    b += "</table>";
    rt.page("Vývoj výkonnosti", b).into_response()
}

pub struct Progress;

impl Module for Progress {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn router(&self, rt: Arc<Runtime>) -> Option<Router> {
        Some(Router::new().route("/", get(page)).route("/data", get(data_route)).with_state(rt))
    }

    fn cards(&self, rt: &Runtime) -> Vec<Card> {
        let today = Local::now().date_naive();
        let Some((r, _)) = runs(rt).ok() else { return vec![] };
        let Some(v) = vo2_at(&r, today) else { return vec![] };
        let before = vo2_at(&r, today - chrono::Duration::days(91));
        let (note, tone) = match before {
            Some(b) if (v - b).round() > 0.0 => (format!("+{:.0} za 3 měsíce", v - b), "ok"),
            Some(b) if (v - b).round() < 0.0 => (format!("{:.0} za 3 měsíce", v - b), "warn"),
            Some(_) => ("beze změny za 3 měsíce".to_string(), ""),
            None => ("z posledních běhů".to_string(), ""),
        };
        let half = latest(&profile_history(rt), "pred_half").and_then(|s| s.parse::<f64>().ok());
        let note = match half {
            Some(s) => format!("{note} · půlmaraton {}", hms(Some(s))),
            None => note,
        };
        vec![Card {
            module: "",
            title: "VO2max".into(),
            value: format!("{v:.0}"),
            unit: String::new(),
            note,
            tone,
            href: "/m/progress".into(),
            permission: Some("progress:read"),
        }]
    }

    fn widgets(&self, rt: &Runtime) -> Vec<Widget> {
        let h = profile_history(rt);
        let vo2 = runs(rt).ok().and_then(|(r, _)| vo2_at(&r, Local::now().date_naive()));
        let half = latest(&h, "pred_half").and_then(|s| s.parse::<f64>().ok());
        if vo2.is_none() && half.is_none() {
            return vec![];
        }
        let mut parts = vec![];
        if let Some(v) = vo2 {
            parts.push(format!("VO2max <b>{v:.0}</b>"));
        }
        if let Some(s) = half {
            parts.push(format!("půlmaraton podle Garminu <b>{}</b>", hms(Some(s))));
        }
        let html = format!("<p>{}. <a href=\"/m/progress\">Vývoj</a></p>", parts.join(", "));
        vec![Widget { title: "Výkonnost".into(), html, permission: Some("progress:read") }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runlab_core::store::Store;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }
    fn run(date: NaiveDate, km: f64, pace_s: f64, hr: Option<f64>, vo2: Option<f64>) -> Run {
        Run { date, distance_m: km * 1000.0, duration_s: km * pace_s, avg_hr: hr, vo2max: vo2 }
    }

    #[test]
    fn mesice() {
        assert_eq!(months_back(d(2026, 2, 15), 3), ["2025-12", "2026-01", "2026-02"]);
    }

    #[test]
    fn objem_a_tempo_na_tepu() {
        let months = months_back(d(2026, 3, 31), 3);
        let runs = vec![
            run(d(2026, 1, 5), 10.0, 330.0, Some(145.0), Some(50.0)),
            run(d(2026, 1, 20), 18.0, 360.0, Some(150.0), None),
            run(d(2026, 3, 2), 10.0, 300.0, Some(144.0), Some(52.0)),
            run(d(2026, 3, 9), 5.0, 270.0, Some(170.0), None), // mimo pásmo
        ];
        let v = monthly_volume(&runs, &months);
        assert_eq!(v[0], (28.0, 1, 18.0));
        assert_eq!(v[1], (0.0, 0, 0.0));
        let band = aerobic_band(200.0);
        assert_eq!(band, (140.0, 160.0));
        let p = pace_at_hr(&runs, &months, band);
        // leden: (3300 + 6480) s / 28 km
        assert!((p[0].unwrap() - 9780.0 / 28.0).abs() < 1e-9);
        assert_eq!(p[1], None);
        assert_eq!(p[2], Some(300.0));
        assert_eq!(vo2_at(&runs, d(2026, 2, 1)), Some(50.0));
        assert_eq!(vo2_at(&runs, d(2026, 3, 31)), Some(52.0));
        assert_eq!(vo2_at(&runs, d(2025, 12, 31)), None);
        assert_eq!(pace_str(349.3), "5:49");
    }

    #[test]
    fn z_tabulek() {
        let dir = std::env::temp_dir().join(format!("runlab-progress-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rt = Runtime::with_env(Store::open(&dir).unwrap(), vec![Arc::new(Progress)], Box::new(|_| None)).unwrap();
        let today = Local::now().date_naive();
        rt.store
            .upsert(
                &PROFILE,
                df!("athlete_id" => [1i64; 3], "source" => ["garmin-bridge", "garmin-bridge", "sheet"],
                    "key" => ["pred_half", "pred_half", "pb_pulmaraton"],
                    "valid_from" => [(today - Duration::days(120)).to_string(), today.to_string(), "2026-01-01".to_string()],
                    "value_json" => ["7000", "6800", "{\"distance\":\"Půlmaraton\",\"time\":\"1:52:10\",\"pace\":\"5:19\"}"])
                .unwrap(),
            )
            .unwrap();
        rt.store
            .upsert(
                &ACTIVITIES,
                df!("id" => ["a", "b"], "athlete_id" => [1i64, 1], "source" => ["garmin-bridge"; 2], "date" => [today.to_string(), today.to_string()],
                    "type" => ["running", "cycling"], "distance_m" => [10000.0, 30000.0], "duration_s" => [3000.0, 3600.0],
                    "vo2max" => [Some(51.0), Some(60.0)])
                .unwrap(),
            )
            .unwrap();
        let h = profile_history(&rt);
        assert_eq!(latest(&h, "pred_half"), Some("6800"));
        let t = predictions_table(&h, today);
        assert!(t.contains("<b>1:53:20</b>") && t.contains("1:56:40") && t.contains("−3:20") && t.contains("1:52:10"), "{t}");
        let (r, _) = runs(&rt).unwrap();
        assert_eq!(r.len(), 1, "kolo se nepočítá");
        let w = Progress.widgets(&rt);
        let d = data(&rt, today).unwrap();
        let _ = std::fs::remove_dir_all(dir);
        let half = &d.predictions[2];
        assert_eq!((half.label, half.now_s, half.then_s), ("půlmaraton", Some(6800.0), Some(7000.0)));
        assert_eq!(half.pb.as_deref(), Some("1:52:10"));
        assert_eq!(d.vo2max, Some(51.0));
        assert_eq!(d.months.len(), MONTHS);
        assert!(w[0].html.contains("VO2max <b>51</b>") && w[0].html.contains("1:53:20"));
    }
}
