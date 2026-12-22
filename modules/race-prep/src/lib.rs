//! Modul `race-prep` (#23): příprava na závody.
//!
//! Jen pohled nad kanonickými tabulkami: závody (`races`), aktivity, plán a profil (tempa z dotazníku
//! trenérky). Nic nezapisuje. U nadcházejícího závodu ukáže odpočet, cílové tempo z cílového času,
//! tempo z dotazníku, objem po týdnech a nejdelší běh za posledních 8 týdnů; u proběhlého závodu
//! dohledá aktivitu z toho dne a porovná výsledek s cílem.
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
    module::{Capability, Manifest, Module, NavEntry, Widget},
    runtime::Runtime,
    schema::{ACTIVITIES, PLAN_ENTRIES, PROFILE, RACES},
    web::{bars_svg_titled, col_f64, col_str, esc, hms},
};
use std::{collections::BTreeMap, sync::Arc};

pub const ID: &str = "race-prep";

static MANIFEST: Manifest = Manifest {
    id: ID,
    name: "Příprava na závody",
    description: "Odpočet do závodů, cílové tempo z cílového času, objem a dlouhé běhy před závodem a výsledek proti cíli.",
    version: 1,
    capabilities: &[Capability::View],
    config: &[],
    permissions: &["race-prep:read"],
    nav: &[NavEntry { label: "Příprava", path: "" }],
    default_enabled: true,
};

/// Kolik týdnů před závodem (nebo před dneškem) se sleduje objem.
pub const WEEKS: i64 = 8;
const RUN_TYPES: &[&str] = &["running", "trail_running", "treadmill_running", "track_running"];

#[derive(Debug, Clone, PartialEq)]
pub struct Race {
    pub id: String,
    pub date: NaiveDate,
    pub name: String,
    pub distance_m: Option<f64>,
    pub goal_s: Option<f64>,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub date: NaiveDate,
    pub name: String,
    pub distance_m: f64,
    pub duration_s: Option<f64>,
}

fn date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()
}

pub fn races(rt: &Runtime) -> Result<Vec<Race>> {
    let Some(df) = rt.store.read(&RACES)? else { return Ok(vec![]) };
    let (id, d, name, note) = (col_str(&df, "id"), col_str(&df, "date"), col_str(&df, "name"), col_str(&df, "note"));
    let (dist, goal) = (col_f64(&df, "distance_m"), col_f64(&df, "goal_time_s"));
    let mut out: Vec<Race> = (0..df.height())
        .filter_map(|i| {
            Some(Race {
                id: id[i].clone(),
                date: date(&d[i])?,
                name: if name[i].is_empty() { "Závod".into() } else { name[i].clone() },
                distance_m: dist[i].filter(|v| *v > 0.0),
                goal_s: goal[i].filter(|v| *v > 0.0),
                note: note[i].clone(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.date.cmp(&b.date).then(a.name.cmp(&b.name)));
    Ok(out)
}

/// Běžecké aktivity (běh, trail, pás, dráha) s nenulovou vzdáleností.
pub fn runs(rt: &Runtime) -> Result<Vec<Run>> {
    let Some(df) = rt.store.read(&ACTIVITIES)? else { return Ok(vec![]) };
    let (d, name, ty) = (col_str(&df, "date"), col_str(&df, "name"), col_str(&df, "type"));
    let (dist, dur) = (col_f64(&df, "distance_m"), col_f64(&df, "duration_s"));
    Ok((0..df.height())
        .filter(|i| RUN_TYPES.contains(&ty[*i].as_str()))
        .filter_map(|i| {
            Some(Run { date: date(&d[i])?, name: name[i].clone(), distance_m: dist[i].filter(|v| *v > 0.0)?, duration_s: dur[i] })
        })
        .collect())
}

/// Nejnovější hodnoty profilu (klíč → text), čísla i řetězce bez uvozovek.
pub fn profile(rt: &Runtime) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(Some(df)) = rt.store.read(&PROFILE) else { return out };
    let Ok(df) = df.lazy().sort(["valid_from"], Default::default()).collect() else { return out };
    for (k, v) in col_str(&df, "key").into_iter().zip(col_str(&df, "value_json")) {
        let v = match serde_json_str(&v) {
            Some(s) => s,
            None => v,
        };
        out.insert(k, v);
    }
    out
}

/// `"4:50"` → `4:50`; jiné JSON hodnoty nechá, jak jsou.
fn serde_json_str(v: &str) -> Option<String> {
    let t = v.trim();
    (t.len() >= 2 && t.starts_with('"') && t.ends_with('"')).then(|| t[1..t.len() - 1].replace("\\\"", "\""))
}

/// Klíč tempa z dotazníku pro vzdálenost závodu (5 km, 10 km, půlmaraton, maraton; ±5 %).
pub fn sheet_pace_key(distance_m: f64) -> Option<&'static str> {
    [(5000.0, "pace_t5"), (10000.0, "pace_t10"), (21097.5, "pace_thalf"), (42195.0, "pace_tmar")]
        .into_iter()
        .find(|(d, _)| (distance_m - d).abs() <= d * 0.05)
        .map(|(_, k)| k)
}

/// Tempo v min/km jako `m:ss` ze sekund na kilometr.
pub fn pace_str(sec_per_km: f64) -> String {
    let s = sec_per_km.round() as i64;
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn goal_pace(r: &Race) -> Option<f64> {
    Some(r.goal_s? / (r.distance_m? / 1000.0))
}

/// Příprava v okně `WEEKS` týdnů končícím dnem `end` (včetně): km po týdnech (od pondělí),
/// nejdelší běh a počet běhů.
#[derive(Debug, PartialEq)]
pub struct Prep {
    pub weeks: Vec<(NaiveDate, f64)>,
    pub longest: Option<Run>,
    pub count: usize,
}

pub fn prep(runs: &[Run], end: NaiveDate) -> Prep {
    let first_monday = end - Duration::days(end.weekday().num_days_from_monday() as i64) - Duration::weeks(WEEKS - 1);
    let mut weeks: Vec<(NaiveDate, f64)> = (0..WEEKS).map(|w| (first_monday + Duration::weeks(w), 0.0)).collect();
    let mut longest: Option<Run> = None;
    let mut count = 0;
    for r in runs.iter().filter(|r| r.date >= first_monday && r.date <= end) {
        let w = ((r.date - first_monday).num_days() / 7) as usize;
        weeks[w].1 += r.distance_m / 1000.0;
        count += 1;
        if longest.as_ref().is_none_or(|l| r.distance_m > l.distance_m) {
            longest = Some(r.clone());
        }
    }
    Prep { weeks, longest, count }
}

/// Aktivita závodu: běh ze dne závodu nejbližší vzdáleností (±15 %), bez vzdálenosti závodu nejdelší běh dne.
pub fn race_result<'a>(r: &Race, runs: &'a [Run]) -> Option<&'a Run> {
    let day: Vec<&Run> = runs.iter().filter(|x| x.date == r.date && x.duration_s.is_some()).collect();
    match r.distance_m {
        Some(d) => day
            .into_iter()
            .filter(|x| (x.distance_m - d).abs() <= d * 0.15)
            .min_by(|a, b| (a.distance_m - d).abs().total_cmp(&(b.distance_m - d).abs())),
        None => day.into_iter().max_by(|a, b| a.distance_m.total_cmp(&b.distance_m)),
    }
}

/// Položky plánu mezi dneškem a závodem (včetně), které ještě nejsou hotové ani vynechané.
fn plan_left(rt: &Runtime, today: NaiveDate, race: NaiveDate) -> usize {
    let Ok(Some(df)) = rt.store.read(&PLAN_ENTRIES) else { return 0 };
    col_str(&df, "date")
        .iter()
        .zip(col_str(&df, "status"))
        .filter(|(d, s)| date(d).is_some_and(|d| d >= today && d <= race) && s != "done" && s != "skipped")
        .count()
}

fn km(m: f64) -> String {
    let k = m / 1000.0;
    if (k - k.round()).abs() < 0.05 {
        format!("{k:.0} km")
    } else {
        format!("{k:.1} km")
    }
}

fn countdown(days: i64) -> String {
    match days {
        0 => "dnes".into(),
        1 => "zítra".into(),
        2..=4 => format!("za {days} dny"),
        5..=13 => format!("za {days} dní"),
        _ => {
            let w = days / 7;
            format!("za {days} dní ({w} {})", if (2..=4).contains(&w) { "týdny" } else { "týdnů" })
        }
    }
}

fn upcoming_card(rt: &Runtime, r: &Race, all_runs: &[Run], prof: &BTreeMap<String, String>, today: NaiveDate) -> String {
    let mut b = format!(
        "<h3>{} – {}</h3><p><b>{}</b>, {}",
        esc(&r.name),
        r.date.format("%-d. %-m. %Y"),
        countdown((r.date - today).num_days()),
        r.distance_m.map(km).unwrap_or_else(|| "vzdálenost neuvedena".into())
    );
    if let Some(g) = r.goal_s {
        b += &format!(", cíl {}", hms(Some(g)));
    }
    b += ".</p><ul>";
    if let Some(p) = goal_pace(r) {
        b += &format!("<li>Cílové tempo <b>{} /km</b></li>", pace_str(p));
    }
    if let Some(v) = r.distance_m.and_then(sheet_pace_key).and_then(|k| prof.get(k)) {
        b += &format!("<li>Tempo z dotazníku trenérky {} /km</li>", esc(v));
    }
    let p = prep(all_runs, today.min(r.date));
    match &p.longest {
        Some(l) => {
            b += &format!(
                "<li>Za posledních {WEEKS} týdnů {} běhů, nejdelší {} ({}, {})",
                p.count,
                km(l.distance_m),
                l.date.format("%-d. %-m."),
                esc(&l.name)
            );
            if let Some(d) = r.distance_m {
                b += &format!(" = {:.0} % vzdálenosti závodu", l.distance_m / d * 100.0);
            }
            b += "</li>";
        }
        None => b += &format!("<li>Za posledních {WEEKS} týdnů žádný běh</li>"),
    }
    let left = plan_left(rt, today, r.date);
    if left > 0 {
        b += &format!("<li>Do závodu zbývá {left} tréninků z plánu (<a href=\"/kalendar\">kalendář</a>)</li>");
    }
    if !r.note.is_empty() {
        b += &format!("<li class=\"mut\">{}</li>", esc(&r.note));
    }
    b += "</ul>";
    let labels: Vec<String> = p.weeks.iter().map(|(d, _)| d.format("%-d.%-m.").to_string()).collect();
    let vals: Vec<Option<f64>> = p.weeks.iter().map(|(_, k)| Some(k.round())).collect();
    b + &bars_svg_titled(&labels, &vals, &format!("Kilometry po týdnech před závodem {}", r.name))
}

fn past_table(past: &[&Race], all_runs: &[Run]) -> String {
    let mut b = String::from(
        "<table><tr><th class=\"l\">Datum</th><th class=\"l\">Závod</th><th>Vzdálenost</th><th>Cíl</th><th>Výsledek</th><th>Tempo</th><th>Proti cíli</th></tr>",
    );
    for r in past.iter().rev() {
        let res = race_result(r, all_runs);
        let time = res.and_then(|x| x.duration_s);
        let diff = match (time, r.goal_s) {
            (Some(t), Some(g)) => {
                let d = (t - g).round();
                let cls = if d <= 0.0 { "ok" } else { "err" };
                format!("<span class=\"{cls}\">{}{}</span>", if d <= 0.0 { "−" } else { "+" }, hms(Some(d.abs())))
            }
            _ => "–".into(),
        };
        b += &format!(
            "<tr><td class=\"l\">{}</td><td class=\"l\">{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{diff}</td></tr>",
            r.date.format("%-d. %-m. %Y"),
            esc(&r.name),
            r.distance_m.map(km).unwrap_or_else(|| "–".into()),
            r.goal_s.map(|g| hms(Some(g))).unwrap_or_else(|| "–".into()),
            time.map(|t| hms(Some(t))).unwrap_or_else(|| "–".into()),
            res.and_then(|x| Some(pace_str(x.duration_s? / (x.distance_m / 1000.0)))).unwrap_or_else(|| "–".into()),
        );
    }
    b + "</table>"
}

#[derive(serde::Serialize)]
pub struct UpcomingData {
    pub id: String,
    pub name: String,
    pub date: String,
    pub days: i64,
    pub countdown: String,
    pub distance_m: Option<f64>,
    pub goal_s: Option<f64>,
    /// Cílové tempo (s/km) z cílového času.
    pub goal_pace: Option<f64>,
    /// Tempo z dotazníku trenérky (text min/km).
    pub coach_pace: Option<String>,
    pub note: String,
    /// Km po týdnech (pondělí, km) za posledních `WEEKS` týdnů.
    pub weeks: Vec<(String, f64)>,
    pub runs: usize,
    pub longest_km: Option<f64>,
    pub longest_date: Option<String>,
    pub longest_name: Option<String>,
    pub plan_left: usize,
}

#[derive(serde::Serialize)]
pub struct PastData {
    pub id: String,
    pub name: String,
    pub date: String,
    pub distance_m: Option<f64>,
    pub goal_s: Option<f64>,
    pub result_s: Option<f64>,
    /// Tempo výsledku (s/km).
    pub pace: Option<f64>,
}

/// Data stránky pro webovou aplikaci (`GET /m/race-prep/data`).
#[derive(serde::Serialize)]
pub struct Data {
    pub upcoming: Vec<UpcomingData>,
    pub past: Vec<PastData>,
    pub goals: Option<String>,
    pub weeks_window: i64,
}

pub fn data(rt: &Runtime, today: NaiveDate) -> Result<Data> {
    let (all, all_runs) = (races(rt)?, runs(rt)?);
    let prof = profile(rt);
    let upcoming = all
        .iter()
        .filter(|r| r.date >= today)
        .map(|r| {
            let p = prep(&all_runs, today.min(r.date));
            UpcomingData {
                id: r.id.clone(),
                name: r.name.clone(),
                date: r.date.to_string(),
                days: (r.date - today).num_days(),
                countdown: countdown((r.date - today).num_days()),
                distance_m: r.distance_m,
                goal_s: r.goal_s,
                goal_pace: goal_pace(r),
                coach_pace: r.distance_m.and_then(sheet_pace_key).and_then(|k| prof.get(k)).cloned(),
                note: r.note.clone(),
                weeks: p.weeks.iter().map(|(d, k)| (d.to_string(), (k * 10.0).round() / 10.0)).collect(),
                runs: p.count,
                longest_km: p.longest.as_ref().map(|l| l.distance_m / 1000.0),
                longest_date: p.longest.as_ref().map(|l| l.date.to_string()),
                longest_name: p.longest.as_ref().map(|l| l.name.clone()),
                plan_left: plan_left(rt, today, r.date),
            }
        })
        .collect();
    let past = all
        .iter()
        .filter(|r| r.date < today)
        .rev()
        .map(|r| {
            let res = race_result(r, &all_runs);
            PastData {
                id: r.id.clone(),
                name: r.name.clone(),
                date: r.date.to_string(),
                distance_m: r.distance_m,
                goal_s: r.goal_s,
                result_s: res.and_then(|x| x.duration_s),
                pace: res.and_then(|x| Some(x.duration_s? / (x.distance_m / 1000.0))),
            }
        })
        .collect();
    Ok(Data { upcoming, past, goals: prof.get("goals").filter(|g| !g.is_empty()).cloned(), weeks_window: WEEKS })
}

async fn data_route(State(rt): State<Arc<Runtime>>) -> Response {
    match data(&rt, Local::now().date_naive()) {
        Ok(d) => Json(d).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

async fn page(State(rt): State<Arc<Runtime>>) -> Response {
    let (all, all_runs) = match (races(&rt), runs(&rt)) {
        (Ok(a), Ok(r)) => (a, r),
        (Err(e), _) | (_, Err(e)) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("Data nejdou načíst: {e}")).into_response(),
    };
    let today = Local::now().date_naive();
    let prof = profile(&rt);
    let (upcoming, past): (Vec<&Race>, Vec<&Race>) = all.iter().partition(|r| r.date >= today);
    let mut b = String::from("<h2>Příprava na závody</h2>");
    if upcoming.is_empty() {
        b += "<p>Žádný nadcházející závod. Závody přicházejí z tabulky trenérky (list Poznámky) nebo je zapíšeš na stránce \
              <a href=\"/zavody\">Závody</a>.</p>";
    }
    for r in &upcoming {
        b += &upcoming_card(&rt, r, &all_runs, &prof, today);
    }
    if let Some(g) = prof.get("goals").filter(|g| !g.is_empty()) {
        b += &format!("<p class=\"mut\">Cíle z dotazníku: {}</p>", esc(g));
    }
    if !past.is_empty() {
        b += "<h2>Proběhlé závody</h2>";
        b += &past_table(&past, &all_runs);
        b += "<p class=\"mut\">Výsledek je běh ze dne závodu s nejbližší vzdáleností (±15 %).</p>";
    }
    rt.page("Příprava na závody", b).into_response()
}

pub struct RacePrep;

impl Module for RacePrep {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn router(&self, rt: Arc<Runtime>) -> Option<Router> {
        Some(Router::new().route("/", get(page)).route("/data", get(data_route)).with_state(rt))
    }

    fn widgets(&self, rt: &Runtime) -> Vec<Widget> {
        let today = Local::now().date_naive();
        let Some(r) = races(rt).ok().and_then(|v| v.into_iter().find(|r| r.date >= today)) else { return vec![] };
        let mut html = format!("<p><b>{}</b> {}", esc(&r.name), countdown((r.date - today).num_days()));
        if let Some(p) = goal_pace(&r) {
            html += &format!(", cílové tempo {} /km", pace_str(p));
        }
        html += ". <a href=\"/m/race-prep\">Příprava</a></p>";
        vec![Widget { title: "Nejbližší závod".into(), html, permission: Some("race-prep:read") }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runlab_core::store::Store;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }
    fn run(date: NaiveDate, km: f64, min: Option<f64>) -> Run {
        Run { date, name: format!("{km} km"), distance_m: km * 1000.0, duration_s: min.map(|m| m * 60.0) }
    }
    fn race(date: NaiveDate, km: Option<f64>, goal_min: Option<f64>) -> Race {
        Race {
            id: "r".into(),
            date,
            name: "Půlka".into(),
            distance_m: km.map(|k| k * 1000.0),
            goal_s: goal_min.map(|m| m * 60.0),
            note: String::new(),
        }
    }

    #[test]
    fn tempa() {
        assert_eq!(pace_str(goal_pace(&race(d(2026, 4, 1), Some(21.0975), Some(110.0))).unwrap()), "5:13");
        assert_eq!(goal_pace(&race(d(2026, 4, 1), None, Some(110.0))), None);
        assert_eq!(sheet_pace_key(21097.0), Some("pace_thalf"));
        assert_eq!(sheet_pace_key(10200.0), Some("pace_t10"));
        assert_eq!(sheet_pace_key(15000.0), None);
        assert_eq!(serde_json_str("\"5:35-5:40\""), Some("5:35-5:40".into()));
        assert_eq!(countdown(3), "za 3 dny");
        assert_eq!(countdown(30), "za 30 dní (4 týdny)");
        assert_eq!(countdown(70), "za 70 dní (10 týdnů)");
    }

    #[test]
    fn objem_pred_zavodem() {
        // konec ve středu 18. 3. 2026: okno začíná v pondělí 26. 1. (8 týdnů)
        let runs = vec![
            run(d(2026, 1, 25), 30.0, Some(180.0)), // před oknem
            run(d(2026, 1, 26), 10.0, Some(55.0)),
            run(d(2026, 3, 15), 18.0, Some(100.0)),
            run(d(2026, 3, 16), 8.0, None),
            run(d(2026, 3, 19), 21.0, Some(110.0)), // po konci
        ];
        let p = prep(&runs, d(2026, 3, 18));
        assert_eq!(p.weeks.len(), 8);
        assert_eq!(p.weeks[0], (d(2026, 1, 26), 10.0));
        assert_eq!(p.weeks[6].1, 18.0);
        assert_eq!(p.weeks[7], (d(2026, 3, 16), 8.0));
        assert_eq!(p.count, 3);
        assert_eq!(p.longest.unwrap().distance_m, 18000.0);
    }

    #[test]
    fn vysledek_zavodu() {
        let day = d(2026, 4, 12);
        let runs = vec![run(day, 2.0, Some(12.0)), run(day, 21.3, Some(108.0)), run(d(2026, 4, 11), 21.1, Some(100.0))];
        assert_eq!(race_result(&race(day, Some(21.0975), None), &runs).unwrap().distance_m, 21300.0);
        assert!(race_result(&race(day, Some(42.195), None), &runs).is_none());
        assert_eq!(race_result(&race(day, None, None), &runs).unwrap().distance_m, 21300.0);
    }

    #[test]
    fn nacteni_z_tabulek() {
        let dir = std::env::temp_dir().join(format!("runlab-race-prep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rt = Runtime::with_env(Store::open(&dir).unwrap(), vec![Arc::new(RacePrep)], Box::new(|_| None)).unwrap();
        rt.store
            .upsert(
                &RACES,
                df!("id" => ["a", "b"], "athlete_id" => [1i64, 1], "source" => ["manual"; 2], "date" => [Some("2099-05-01"), None],
                    "name" => ["Půlmaraton", "bez data"], "distance_m" => [Some(21097.5), None], "goal_time_s" => [Some(6600.0), None])
                .unwrap(),
            )
            .unwrap();
        rt.store
            .upsert(
                &PROFILE,
                df!("athlete_id" => [1i64, 1], "source" => ["sheet"; 2], "key" => ["pace_thalf", "pace_thalf"],
                    "valid_from" => ["2026-01-01", "2026-06-01"], "value_json" => ["\"5:40\"", "\"5:30\""])
                .unwrap(),
            )
            .unwrap();
        rt.store
            .upsert(
                &ACTIVITIES,
                df!("id" => ["x", "y"], "athlete_id" => [1i64, 1], "source" => ["manual"; 2], "date" => ["2026-03-01", "2026-03-02"],
                    "type" => ["running", "cycling"], "distance_m" => [12000.0, 40000.0], "duration_s" => [3600.0, 5400.0])
                .unwrap(),
            )
            .unwrap();
        let r = races(&rt).unwrap();
        assert_eq!(r.len(), 1, "závod bez data se přeskočí");
        assert_eq!(profile(&rt)["pace_thalf"], "5:30", "platí nejnovější hodnota");
        assert_eq!(runs(&rt).unwrap().len(), 1, "kolo se nepočítá");
        let w = RacePrep.widgets(&rt);
        let d = data(&rt, NaiveDate::from_ymd_opt(2026, 3, 3).unwrap()).unwrap();
        let _ = std::fs::remove_dir_all(dir);
        assert!(w[0].html.contains("Půlmaraton") && w[0].html.contains("5:13"));
        let u = &d.upcoming[0];
        assert_eq!((u.name.as_str(), u.weeks.len(), u.runs), ("Půlmaraton", WEEKS as usize, 1));
        assert_eq!(u.longest_km, Some(12.0));
        assert_eq!(u.coach_pace.as_deref(), Some("5:30"));
        assert!((u.goal_pace.unwrap() - 312.84).abs() < 0.1);
        assert!(d.past.is_empty());
    }
}
