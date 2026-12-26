//! Modul `garmin-bridge`: aktivity a denní zdraví z Garmin Connect přes Python most.
//!
//! Most (services/garmin-bridge) drží jediné přihlášení ke Garminu; modul ho jen volá,
//! data převádí do kanonických tabulek a ukládá pod zdrojem `garmin-bridge`.
mod client;
pub mod push;

pub use client::{activities_df, laps_df, scheduled, scheduled_df, stream_df, Garmin, SOURCE, WATCH_TARGET};

use anyhow::Result;
use chrono::{Duration, Local, NaiveDate};
use runlab_core::{
    jobs::{self, BoxFuture, Event, JobOutcome, JobSpec},
    module::{Capability, ConfigField, Manifest, Module, ModuleConfig},
    runtime::Runtime,
    schema::{ACTIVITIES, ACTIVITY_LAPS, DEFAULT_ATHLETE, HEALTH_DAILY, PROFILE, RACES, WORKOUT_STATUS},
    web::{col_f64, col_str},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration as StdDuration,
};

/// Most odmítá kratší klíč (viz services/garmin-bridge/server.py).
const MIN_KEY_LEN: usize = 32;
const INTERVAL: StdDuration = StdDuration::from_secs(30 * 60);

static MANIFEST: Manifest = Manifest {
    id: SOURCE,
    name: "Garmin (Python most)",
    description: "Aktivity, denní zdraví a tréninky v kalendáři z Garmin Connect přes službu garmin-connect (knihovna garminconnect).",
    version: 1,
    capabilities: &[Capability::ActivitySource, Capability::HealthSource, Capability::WorkoutTarget],
    config: &[
        ConfigField {
            key: "url",
            label: "Adresa mostu",
            env: "GARMIN_URL",
            secret: false,
            required: true,
            default: Some("http://garmin-connect:8000"),
        },
        ConfigField { key: "api_key", label: "API klíč mostu", env: "GARMIN_API_KEY", secret: true, required: true, default: None },
        ConfigField {
            key: "sync_from",
            label: "Historie od (RRRR-MM-DD, jen první synchronizace)",
            env: "SYNC_FROM",
            secret: false,
            required: false,
            default: None,
        },
        ConfigField {
            key: "push",
            label: "Tréninky do hodinek (vypnuto / nasucho / zapisovat)",
            env: "GARMIN_PUSH",
            secret: false,
            required: false,
            default: Some("nasucho"),
        },
        ConfigField {
            key: "device_id",
            label: "Hodinky pro odeslání (deviceId; prázdné = jediné nebo hlavní zařízení)",
            env: "GARMIN_DEVICE_ID",
            secret: false,
            required: false,
            default: None,
        },
    ],
    permissions: &["garmin:sync"],
    nav: &[],
    default_enabled: true,
};

pub struct GarminBridge {
    http: reqwest::Client,
    /// Pauza mezi dny zdraví, ať most (a Garmin) nezahltíme.
    pause: StdDuration,
    fails: Fails,
}

impl GarminBridge {
    pub fn new() -> Result<Self> {
        Ok(GarminBridge { http: reqwest::Client::builder().timeout(StdDuration::from_secs(120)).build()?, pause: StdDuration::from_millis(300), fails: Fails::default() })
    }

}

fn client(http: &reqwest::Client, cfg: &ModuleConfig) -> Garmin {
    Garmin {
        base: cfg.get("url").unwrap_or_default().trim_end_matches('/').to_string(),
        key: cfg.get("api_key").unwrap_or_default().to_string(),
        http: http.clone(),
    }
}

/// Okno kalendáře Garminu: týden zpět a šest týdnů dopředu (most povolí nejvýš 90 dní).
const CAL_BACK: i64 = 7;
const CAL_AHEAD: i64 = 42;

/// Tréninky naplánované v kalendáři Garminu (i ty, které tam poslalo n8n). Okno se pokaždé
/// nahradí celé, takže zmizí i tréninky, které někdo z kalendáře odebral.
async fn sync_calendar(rt: Arc<Runtime>, sc: Garmin) -> Result<JobOutcome> {
    let today = Local::now().date_naive();
    let (from, to) = (today - Duration::days(CAL_BACK), today + Duration::days(CAL_AHEAD));
    let items = scheduled(&sc.get(&format!("/calendar?start={from}&end={to}")).await?);
    use polars::prelude::{col, lit};
    let (f, t) = (from.to_string(), to.to_string());
    let old = col("target")
        .eq(lit(WATCH_TARGET))
        .and(col("state").eq(lit("scheduled")))
        .and(col("date").gt_eq(lit(f.as_str())))
        .and(col("date").lt_eq(lit(t.as_str())));
    rt.store.replace(&WORKOUT_STATUS, old, scheduled_df(&items)?)?;
    Ok(JobOutcome { records: items.len() as i64, message: format!("tréninky v kalendáři Garminu {from} až {to}: {}", items.len()) })
}

/// Aktivity: první běh stáhne historii (od `sync_from`, jinak rok zpět), další jen posledních 14 dní.
async fn sync_activities(rt: Arc<Runtime>, sc: Garmin) -> Result<JobOutcome> {
    let today = Local::now().date_naive();
    // Bez jediné hodnoty VO2max (data z doby před #24) se historie stáhne znovu, ať se doplní.
    let from = if rt.store.exists(&ACTIVITIES) && has_vo2max(&rt) {
        today - Duration::days(14)
    } else {
        rt.config(SOURCE)
            .get("sync_from")
            .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
            .unwrap_or_else(|| today - Duration::days(365))
    };
    let acts = client::fetch_activities(&sc, from, today).await?;
    let n = acts.height();
    rt.store.upsert(&ACTIVITIES, acts)?;
    rt.publish(Event::ActivitiesImported { source: SOURCE.into(), count: n });
    Ok(JobOutcome { records: n as i64, message: format!("aktivity od {from}: {n}") })
}

fn has_vo2max(rt: &Runtime) -> bool {
    rt.store.read(&ACTIVITIES).ok().flatten().is_some_and(|df| col_f64(&df, "vo2max").iter().any(Option::is_some))
}

/// Predikce závodních časů z Garminu do profilu (`pred_5k` … `pred_marathon`, sekundy).
/// Nový řádek jen při změně, takže v profilu vzniká historie predikcí.
async fn sync_predictions(rt: Arc<Runtime>, sc: Garmin) -> Result<JobOutcome> {
    let today = Local::now().date_naive();
    let v = sc.get("/race-predictions").await?;
    let Some((day, vals)) = client::predictions(&v, today) else {
        return Ok(JobOutcome { records: 0, message: "Garmin predikce nevrátil".into() });
    };
    let latest = latest_profile(&rt)?;
    let changed: Vec<(&str, f64)> = vals.into_iter().filter(|(k, s)| latest.get(*k).is_none_or(|old| (old - s).abs() >= 1.0)).collect();
    if changed.is_empty() {
        return Ok(JobOutcome { records: 0, message: "predikce beze změny".into() });
    }
    let n = changed.len();
    let df = polars::df!(
        "athlete_id" => vec![DEFAULT_ATHLETE; n], "source" => vec![SOURCE; n],
        "key" => changed.iter().map(|(k, _)| *k).collect::<Vec<_>>(), "valid_from" => vec![day.clone(); n],
        "value_json" => changed.iter().map(|(_, s)| format!("{s:.0}")).collect::<Vec<_>>()
    )?;
    rt.store.upsert(&PROFILE, df)?;
    Ok(JobOutcome { records: n as i64, message: format!("změněné predikce: {n} (k {day})") })
}

/// Závody z kalendáře Garminu (#144): rok zpět a rok dopředu, jediný zdroj závodů, na které se člověk připravuje.
/// Závody, které z Garminu zmizely, se v tomto období smažou.
async fn sync_races(rt: Arc<Runtime>, sc: Garmin) -> Result<JobOutcome> {
    use polars::prelude::*;
    let today = Local::now().date_naive();
    let (from, mid, to) = (today - Duration::days(365), today, today + Duration::days(365));
    let mut events = client::race_events(&sc.get(&format!("/events?start={from}&end={mid}")).await?);
    events.extend(client::race_events(&sc.get(&format!("/events?start={}&end={to}", mid + Duration::days(1))).await?));
    let mut seen = std::collections::HashSet::new();
    events.retain(|e| seen.insert(e.id.clone()));
    let n = events.len();
    let note = |e: &client::RaceEvent| {
        let mut parts = vec![];
        if e.primary {
            parts.push("hlavní závod v Garminu".to_string());
        }
        if let Some(l) = &e.location {
            parts.push(l.clone());
        }
        parts.join(", ")
    };
    let df = df!(
        "id" => events.iter().map(|e| runlab_core::schema::record_id(SOURCE, &e.id)).collect::<Vec<_>>(),
        "athlete_id" => vec![DEFAULT_ATHLETE; n],
        "source" => vec![SOURCE; n],
        "external_id" => events.iter().map(|e| e.id.clone()).collect::<Vec<_>>(),
        "date" => events.iter().map(|e| e.date.clone()).collect::<Vec<_>>(),
        "name" => events.iter().map(|e| e.name.clone()).collect::<Vec<_>>(),
        "distance_m" => events.iter().map(|e| e.distance_m).collect::<Vec<_>>(),
        "goal_time_s" => events.iter().map(|e| e.goal_time_s).collect::<Vec<_>>(),
        "note" => events.iter().map(note).collect::<Vec<_>>(),
    )?;
    let window = col("source").eq(lit(SOURCE)).and(col("date").gt_eq(lit(from.to_string()))).and(col("date").lt_eq(lit(to.to_string())));
    rt.store.replace(&RACES, window, df)?;
    let next = events.iter().filter(|e| e.date >= today.to_string()).min_by(|a, b| a.date.cmp(&b.date));
    Ok(JobOutcome {
        records: n as i64,
        message: match next {
            Some(e) => format!("{n} závodů, nejbližší {} {}", e.date, e.name),
            None => format!("{n} závodů, žádný nadcházející"),
        },
    })
}

/// Kolik dní dopředu se tréninky posílají (od zítřka; dnešní se už nemění).
const PUSH_AHEAD: i64 = 13;

/// Tréninky z plánu do kalendáře Garminu a hodinek (#106). Režim `nasucho` jen spočítá akce
/// a zapíše je do `workout_status` jako `pending`; `zapisovat` je provede.
async fn sync_push(rt: Arc<Runtime>, sc: Garmin, mode: String, device: Option<i64>) -> Result<JobOutcome> {
    use polars::prelude::*;
    use runlab_core::{schema::WORKOUTS, watch_api, workout::Workout, zones::Timeline};
    let write = match mode.as_str() {
        "vypnuto" | "off" => return Ok(JobOutcome { records: 0, message: "odesílání do hodinek je vypnuté".into() }),
        "zapisovat" | "zapis" | "on" => true,
        "nasucho" | "dry" | "" => false,
        x => anyhow::bail!("neznámý režim odesílání {x:?} (vypnuto / nasucho / zapisovat)"),
    };
    let today = Local::now().date_naive();
    let (from, to) = ((today + Duration::days(1)).to_string(), (today + Duration::days(PUSH_AHEAD)).to_string());
    let plans: HashMap<String, watch_api::Item> = watch_api::items(&rt, &from, &to)?
        .into_iter()
        .filter(|i| i.kind == "Běh" && (i.status == "planned" || i.status == "modified"))
        .map(|i| (i.id.clone(), i))
        .collect();
    let Some(wdf) = rt.store.read(&WORKOUTS)? else {
        return Ok(JobOutcome { records: 0, message: "žádné převedené tréninky".into() });
    };
    let tl = Timeline::load(&rt);
    let (pid, name, steps, status, reason, phash) =
        (col_str(&wdf, "plan_entry_id"), col_str(&wdf, "name"), col_str(&wdf, "steps_json"), col_str(&wdf, "status"), col_str(&wdf, "reason"), col_str(&wdf, "plan_hash"));
    let (mut ready, mut review) = (vec![], vec![]);
    for i in 0..wdf.height() {
        let Some(p) = plans.get(&pid[i]) else { continue };
        if status[i] != "ok" {
            review.push((p.date.clone(), reason[i].clone()));
            continue;
        }
        let (zones, _) = watch_api::zones(&tl, &p.date);
        let built = serde_json::from_str::<Vec<runlab_core::workout::Step>>(&steps[i])
            .map_err(anyhow::Error::from)
            .and_then(|s| push::garmin_workout(&Workout { name: name[i].clone(), steps: s }, &zones));
        match built {
            Ok(w) => {
                let zsig: Vec<String> = zones.iter().map(|z| format!("{}-{}", z.low, z.high)).collect();
                ready.push(push::Ready {
                    plan_id: p.id.clone(),
                    date: p.date.clone(),
                    text: p.text.clone(),
                    name: name[i].clone(),
                    hash: push::hash(&format!("{}|{}", phash[i], zsig.join(","))),
                    workout: w,
                });
            }
            Err(e) => review.push((p.date.clone(), e.to_string())),
        }
    }
    ready.sort_by(|a, b| a.date.cmp(&b.date));
    let cal_to = (today + Duration::days(PUSH_AHEAD + 14)).to_string();
    let cal = push::cal_entries(&sc.get(&format!("/calendar?start={today}&end={cal_to}")).await?);
    let actions = push::decide(&ready, &cal);
    let device = match (write, device) {
        (true, None) => sc.get("/devices").await.ok().as_ref().and_then(push::pick_device),
        (_, d) => d,
    };
    let now = Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    let (mut rows, mut n_create, mut n_update, mut n_same, mut n_fail) = (vec![], 0, 0, 0, 0);
    for (p, a) in ready.iter().zip(&actions) {
        let wid = runlab_core::schema::record_id("plan-parser", &p.plan_id);
        let (state, ext, err): (&str, Option<String>, Option<String>) = match a {
            push::Action::Skip(r) if r == "beze změny" => {
                n_same += 1;
                continue;
            }
            push::Action::Skip(r) => {
                n_fail += 1;
                ("failed", None, Some(r.clone()))
            }
            _ if !write => {
                if matches!(a, push::Action::Create { .. }) { n_create += 1 } else { n_update += 1 }
                let what = match a {
                    push::Action::Create { .. } => "vytvořit".to_string(),
                    push::Action::Update { move_to: Some(d), .. } => format!("přepsat a přesunout na {d}"),
                    _ => "přepsat".to_string(),
                };
                ("pending", None, Some(format!("nasucho: {what}")))
            }
            push::Action::Create { date } => match push_create(&sc, p, date, device).await {
                Ok(id) => {
                    n_create += 1;
                    ("sent", Some(id.to_string()), None)
                }
                Err(e) => {
                    n_fail += 1;
                    ("failed", None, Some(e.to_string()))
                }
            },
            push::Action::Update { workout_id, schedule_id, move_to } => match push_update(&sc, p, *workout_id, *schedule_id, move_to.as_deref(), device).await {
                Ok(()) => {
                    n_update += 1;
                    ("sent", Some(workout_id.to_string()), None)
                }
                Err(e) => {
                    n_fail += 1;
                    ("failed", None, Some(e.to_string()))
                }
            },
        };
        rows.push((wid, ext, p.date.clone(), state, err, p.name.clone()));
    }
    if !rows.is_empty() {
        let n = rows.len();
        let df = df!(
            "athlete_id" => vec![DEFAULT_ATHLETE; n],
            "workout_id" => rows.iter().map(|r| r.0.clone()).collect::<Vec<_>>(),
            "target" => vec![WATCH_TARGET; n],
            "external_id" => rows.iter().map(|r| r.1.clone()).collect::<Vec<_>>(),
            "date" => rows.iter().map(|r| r.2.clone()).collect::<Vec<_>>(),
            "state" => rows.iter().map(|r| r.3.to_string()).collect::<Vec<_>>(),
            "sent_at" => vec![now.clone(); n],
            "error" => rows.iter().map(|r| r.4.clone()).collect::<Vec<_>>(),
            "name" => rows.iter().map(|r| r.5.clone()).collect::<Vec<_>>(),
            "sport" => vec!["running"; n],
        )?;
        rt.store.upsert(&WORKOUT_STATUS, df)?;
    }
    if write && n_create + n_update > 0 {
        // kalendář v runlabu hned ukáže, co je v hodinkách
        let _ = sync_calendar(rt.clone(), sc).await;
    }
    let prefix = if write { "" } else { "nasucho: " };
    let mut msg = format!("{prefix}vytvořit {n_create}, přepsat {n_update}, beze změny {n_same}");
    if n_fail > 0 {
        msg += &format!(", nejde {n_fail}");
    }
    if !review.is_empty() {
        msg += &format!(", ke kontrole {} ({})", review.len(), review.iter().map(|r| r.0.as_str()).collect::<Vec<_>>().join(", "));
    }
    if write && device.is_none() && n_create + n_update > 0 {
        msg += "; hodinky neurčené, trénink je jen v kalendáři Garminu";
    }
    Ok(JobOutcome { records: (n_create + n_update) as i64, message: msg })
}

async fn push_create(sc: &Garmin, p: &push::Ready, date: &str, device: Option<i64>) -> Result<i64> {
    use reqwest::Method;
    let created = sc.send(Method::POST, "/workouts", &push::with_marker(p)).await?;
    let id = created.get("workoutId").and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok())).ok_or_else(|| anyhow::anyhow!("most nevrátil workoutId"))?;
    sc.send(Method::POST, &format!("/workouts/{id}/schedule"), &serde_json::json!({ "date": date })).await?;
    if let Some(d) = device {
        sc.send(Method::POST, &format!("/workouts/{id}/push"), &serde_json::json!({ "deviceId": d })).await?;
    }
    Ok(id)
}

async fn push_update(sc: &Garmin, p: &push::Ready, workout_id: i64, schedule_id: i64, move_to: Option<&str>, device: Option<i64>) -> Result<()> {
    use reqwest::Method;
    sc.send(Method::PUT, &format!("/workouts/{workout_id}"), &push::with_marker(p)).await?;
    if let Some(d) = move_to {
        sc.send(Method::PUT, &format!("/calendar/{schedule_id}"), &serde_json::json!({ "date": d })).await?;
    }
    if let Some(d) = device {
        sc.send(Method::POST, &format!("/workouts/{workout_id}/push"), &serde_json::json!({ "deviceId": d })).await?;
    }
    Ok(())
}

/// Nastavení tepových zón z Garminu do profilu (#122); nový záznam jen při změně.
/// Jádro je použije, když pro daný den není laktátový test.
async fn sync_hr_zones(rt: Arc<Runtime>, sc: Garmin) -> Result<JobOutcome> {
    let v = sc.get("/hr-zones").await?;
    let Some((from, max, note)) = client::hr_zones(&v) else {
        return Ok(JobOutcome { records: 0, message: "Garmin nevrátil použitelné zóny".into() });
    };
    let z = runlab_core::zones::ZoneSet { from, max, note, ..Default::default() };
    let today = Local::now().date_naive().to_string();
    Ok(if runlab_core::zones::save_garmin(&rt, SOURCE, &today, &z)? {
        JobOutcome { records: 1, message: format!("nové nastavení zón od {today}") }
    } else {
        JobOutcome { records: 0, message: "zóny beze změny".into() }
    })
}

/// Nejnovější predikce z Garminu uložené v profilu.
fn latest_profile(rt: &Runtime) -> Result<std::collections::HashMap<String, f64>> {
    use polars::prelude::*;
    let mut out = std::collections::HashMap::new();
    let Some(df) = rt.store.read(&PROFILE)? else { return Ok(out) };
    let df = df.lazy().filter(col("source").eq(lit(SOURCE))).sort(["valid_from"], Default::default()).collect()?;
    for (k, v) in col_str(&df, "key").into_iter().zip(col_str(&df, "value_json")) {
        if let Ok(s) = v.trim().parse::<f64>() {
            out.insert(k, s);
        }
    }
    Ok(out)
}

/// Zdraví: první běh 30 dní zpět, další jen poslední 3 dny (Garmin data dopočítává se zpožděním).
async fn sync_health(rt: Arc<Runtime>, sc: Garmin, pause: StdDuration) -> Result<JobOutcome> {
    let today = Local::now().date_naive();
    let days = if rt.store.exists(&HEALTH_DAILY) { 3 } else { 30 };
    let (mut ok, mut failed) = (0, 0);
    for i in 0..days {
        match client::fetch_wellness_day(&sc, today - Duration::days(i)).await {
            Ok(df) => {
                rt.store.upsert(&HEALTH_DAILY, df)?;
                ok += 1;
            }
            Err(_) => failed += 1,
        }
        tokio::time::sleep(pause).await;
    }
    if ok == 0 {
        anyhow::bail!("žádný den zdraví se nepodařilo načíst ({failed} chyb)");
    }
    rt.publish(Event::HealthUpdated { source: SOURCE.into(), count: ok });
    Ok(JobOutcome { records: ok as i64, message: format!("dny zdraví: {ok}, chyb: {failed}") })
}

/// Kolik aktivit za jeden běh jobu `detaily` (Garmin nezahlcovat; zbytek doběhne příště).
/// Při běhu každých 30 minut to je zhruba 1000 aktivit denně, celá historie se tak doplní postupně.
const DETAILS_PER_RUN: usize = 20;
/// Od kolika neúspěšných pokusů hlásit aktivitu jako „opakovaně selhává“.
const DETAILS_REPORT_FAILS: u32 = 3;

/// Neúspěšné pokusy o detail podle id aktivity (jen v paměti, do restartu).
type Fails = Arc<Mutex<HashMap<String, u32>>>;

/// Kola a časové řady k aktivitám z Garminu, které je ještě nemají: nejnovější první, postupně
/// celá historie. Zapsaná řada (i prázdná) značí „staženo“, takže se aktivita nestahuje znovu.
async fn sync_details(rt: Arc<Runtime>, sc: Garmin, pause: StdDuration, fails: Fails) -> Result<JobOutcome> {
    let Some(df) = rt.store.read(&ACTIVITIES)? else {
        return Ok(JobOutcome { records: 0, message: "zatím žádné aktivity".into() });
    };
    use polars::prelude::*;
    let df = df
        .lazy()
        .filter(col("source").eq(lit(SOURCE)))
        .sort(["start"], SortMultipleOptions::default().with_order_descending(true))
        .collect()?;
    let tries = |id: &str| fails.lock().unwrap_or_else(|e| e.into_inner()).get(id).copied().unwrap_or(0);
    let mut missing: Vec<(u32, String, String)> = col_str(&df, "id")
        .into_iter()
        .zip(col_str(&df, "external_id"))
        .filter(|(id, _)| !rt.store.has_stream(id))
        .map(|(id, ext)| (tries(&id), id, ext))
        .collect();
    // nejdřív bez neúspěchů (stabilní řazení drží nejnovější první); selhávající jdou na konec fronty,
    // takže neblokují ostatní, a výpadek mostu je natrvalo nevyřadí
    missing.sort_by_key(|m| m.0);
    let flaky = missing.iter().filter(|m| m.0 >= DETAILS_REPORT_FAILS).count();
    let todo: Vec<(String, String)> = missing.iter().take(DETAILS_PER_RUN).map(|(_, id, ext)| (id.clone(), ext.clone())).collect();
    let mut failed_ids = vec![];
    let (mut ok, mut failed, mut last_err) = (0, 0, String::new());
    for (id, ext) in &todo {
        let res: Result<()> = async {
            let splits = sc.get(&format!("/activities/{ext}/splits")).await?;
            let details = sc.get(&format!("/activities/{ext}/details")).await?;
            let laps = laps_df(id, &splits)?;
            if laps.height() > 0 {
                rt.store.upsert(&ACTIVITY_LAPS, laps)?;
            }
            rt.store.write_stream(id, stream_df(id, &details)?)?;
            Ok(())
        }
        .await;
        match res {
            Ok(()) => ok += 1,
            Err(e) => {
                failed += 1;
                failed_ids.push(id.clone());
                last_err = format!("{id}: {e:#}");
            }
        }
        tokio::time::sleep(pause).await;
    }
    {
        let mut f = fails.lock().unwrap_or_else(|e| e.into_inner());
        for id in failed_ids {
            *f.entry(id).or_default() += 1;
        }
    }
    if ok == 0 && failed > 0 {
        anyhow::bail!("žádný detail aktivity se nepodařilo stáhnout ({failed} chyb, poslední {last_err})");
    }
    let left = missing.len() - ok;
    let mut msg = format!("detaily aktivit: {ok}, chyb: {failed}, zbývá: {left}");
    if flaky > 0 {
        msg += &format!(" (z toho opakovaně selhává: {flaky})");
    }
    if failed > 0 {
        msg += &format!(", poslední chyba {last_err}");
    }
    Ok(JobOutcome { records: ok as i64, message: msg })
}

impl Module for GarminBridge {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn check(&self, cfg: &ModuleConfig) -> Result<()> {
        let missing = cfg.missing(&MANIFEST);
        if !missing.is_empty() {
            anyhow::bail!("chybí nastavení: {}", missing.join(", "));
        }
        if cfg.get("api_key").is_some_and(|k| k.len() < MIN_KEY_LEN) {
            anyhow::bail!("GARMIN_API_KEY je kratší než {MIN_KEY_LEN} znaků, most ho odmítne");
        }
        if let Some(d) = cfg.get("sync_from") {
            NaiveDate::parse_from_str(d, "%Y-%m-%d").map_err(|_| anyhow::anyhow!("sync_from není datum RRRR-MM-DD: {d}"))?;
        }
        Ok(())
    }

    /// Po importu nových aktivit hned stáhnout jejich detaily (grafy a mapu), nečekat na další běh.
    fn on_event(&self, rt: &Arc<Runtime>, event: &Event) -> BoxFuture<()> {
        let fresh = matches!(event, Event::ActivitiesImported { source, count } if source == SOURCE && *count > 0);
        let rt = rt.clone();
        Box::pin(async move {
            if fresh {
                // ve vlastní úloze: stahování trvá, smyčka událostí nesmí čekat
                tokio::spawn(async move { jobs::run_job(&rt, SOURCE, "detaily").await });
            }
        })
    }

    fn jobs(&self) -> Vec<JobSpec> {
        let (http, http2, http3, http4, http5, http6, http7, pause) =
            (self.http.clone(), self.http.clone(), self.http.clone(), self.http.clone(), self.http.clone(), self.http.clone(), self.http.clone(), self.pause);
        let http8 = self.http.clone();
        let fails = self.fails.clone();
        vec![
            JobSpec::new("aktivity", "Aktivity z Garminu", INTERVAL, move |rt| {
                let sc = client(&http, &rt.config(SOURCE));
                sync_activities(rt, sc)
            }),
            JobSpec::new("zdravi", "Denní zdraví z Garminu", INTERVAL, move |rt| {
                let sc = client(&http2, &rt.config(SOURCE));
                sync_health(rt, sc, pause)
            }),
            JobSpec::new("detaily", "Kola a časové řady aktivit", INTERVAL, move |rt| {
                let sc = client(&http3, &rt.config(SOURCE));
                sync_details(rt, sc, pause, fails.clone())
            }),
            JobSpec::new("predikce", "Predikce závodních časů z Garminu", INTERVAL * 12, move |rt| {
                let sc = client(&http4, &rt.config(SOURCE));
                sync_predictions(rt, sc)
            }),
            JobSpec::new("zony", "Tepové zóny z nastavení Garminu", INTERVAL * 12, move |rt| {
                let sc = client(&http6, &rt.config(SOURCE));
                sync_hr_zones(rt, sc)
            }),
            JobSpec::new("kalendar", "Tréninky v kalendáři Garminu", INTERVAL, move |rt| {
                let sc = client(&http5, &rt.config(SOURCE));
                sync_calendar(rt, sc)
            }),
            JobSpec::new("zavody", "Závody z kalendáře Garminu", INTERVAL * 4, move |rt| {
                let sc = client(&http8, &rt.config(SOURCE));
                sync_races(rt, sc)
            }),
            JobSpec::new("hodinky", "Tréninky z plánu do hodinek", INTERVAL, move |rt| {
                let cfg = rt.config(SOURCE);
                let sc = client(&http7, &cfg);
                let (mode, device) = (cfg.get("push").unwrap_or("nasucho").trim().to_lowercase(), cfg.get("device_id").and_then(|d| d.trim().parse().ok()));
                sync_push(rt, sc, mode, device)
            }),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::Query, http::HeaderMap, routing::get, Json, Router};
    use polars::prelude::df;
    use runlab_core::{jobs, store::Store};
    use serde_json::json;

    const KEY: &str = "kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk";

    /// Falešný most se syntetickými daty: kontroluje Bearer klíč a balí odpověď do `{data}`.
    async fn fake_bridge() -> String {
        fn auth(h: &HeaderMap) -> bool {
            h.get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {KEY}"))
        }
        // počítadlo volání kalendáře, vlastní pro každý falešný most
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let app = Router::new()
            .route(
                "/activities/by-date",
                get(|h: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
                    if !auth(&h) {
                        return (axum::http::StatusCode::UNAUTHORIZED, Json(json!({"error": "unauthorized"})));
                    }
                    let start = q.get("start").cloned().unwrap_or_default();
                    (
                        axum::http::StatusCode::OK,
                        Json(json!({"data": [{
                            "activityId": 1001, "activityName": "Syntetický běh", "startTimeLocal": format!("{start} 07:00:00"),
                            "activityType": {"typeKey": "running"}, "distance": 10000.0, "duration": 3000.0, "averageSpeed": 3.33
                        }]})),
                    )
                }),
            )
            .route(
                "/race-predictions",
                get(|| async {
                    Json(json!({"data": {"calendarDate": "2026-03-01", "time5K": 1490.0, "time10K": 3105.4,
                        "timeHalfMarathon": 6890.0, "timeMarathon": 0}}))
                }),
            )
            .route(
                "/hr-zones",
                get(|| async {
                    Json(json!({"data": [
                        {"sport": "DEFAULT", "trainingMethod": "HR_MAX", "zone1Floor": 100, "zone2Floor": 120, "zone3Floor": 135, "zone4Floor": 150, "zone5Floor": 160, "maxHeartRateUsed": 185},
                        {"sport": "RUNNING", "trainingMethod": "LACTATE_THRESHOLD", "zone1Floor": 110, "zone2Floor": 130, "zone3Floor": 144, "zone4Floor": 154, "zone5Floor": 160, "maxHeartRateUsed": 186}
                    ]}))
                }),
            )
            .route(
                "/activities/{id}/splits",
                get(|| async {
                    Json(json!({"data": {"lapDTOs": [
                        {"lapIndex": 1, "distance": 1000.0, "duration": 300.0, "averageHR": 140.0, "averageSpeed": 3.33},
                        {"lapIndex": 2, "distance": 1000.0, "duration": 290.0, "averageHR": 150.0}
                    ]}}))
                }),
            )
            .route(
                "/activities/{id}/details",
                get(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                    if id.ends_with('3') {
                        return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "BRIDGE_INTERNAL_ERROR"})));
                    }
                    (
                        axum::http::StatusCode::OK,
                        Json(json!({"data": {
                            "metricDescriptors": [{"metricsIndex": 0, "key": "directHeartRate"}, {"metricsIndex": 2, "key": "sumDuration"},
                                                  {"metricsIndex": 1, "key": "directSpeed"}],
                            "activityDetailMetrics": [{"metrics": [120.0, 3.1, 0.0]}, {"metrics": [130.0, null, 5.0]}, {"metrics": [131.0]}]
                        }})),
                    )
                }),
            )
            .route(
                "/calendar",
                get(move |Query(q): Query<HashMap<String, String>>| async move {
                    // první volání dva tréninky, další už jen jeden (druhý někdo z kalendáře odebral)
                    let n = calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let from = NaiveDate::parse_from_str(&q["start"], "%Y-%m-%d").unwrap();
                    assert!(q.contains_key("end"));
                    let (d1, d2) = ((from + Duration::days(8)).to_string(), (from + Duration::days(9)).to_string());
                    let mut items = vec![json!({"workoutScheduleId": 501, "workoutId": 77, "date": d1, "workoutName": "Syntetické intervaly",
                        "sportTypeKey": "running"})];
                    if n == 0 {
                        items.push(json!({"id": 502, "workout": {"workoutId": 78, "workoutName": "Syntetický klus"}, "calendarDate": format!("{d2}T00:00:00")}));
                    }
                    Json(json!({"data": items}))
                }),
            )
            .route("/wellness/hrv", get(|| async { Json(json!({"data": {"hrvSummary": {"lastNightAvg": 50.0}}})) }))
            .route("/wellness/rhr", get(|| async { Json(json!({"data": null})) }))
            .route("/wellness/sleep", get(|| async { Json(json!({"data": {"dailySleepDTO": {"sleepTimeSeconds": 27000.0}}})) }))
            .route(
                "/wellness/readiness",
                get(|| async {
                    Json(json!({"data": [
                        {"timestamp": "2026-01-05T14:00:00.0", "score": 40, "inputContext": "UPDATE_REALTIME_VARIABLES"},
                        {"timestamp": "2026-01-05T05:30:00.0", "score": 70, "inputContext": "AFTER_WAKEUP_RESET"}
                    ]}))
                }),
            )
            .route(
                "/wellness/body-battery",
                get(|| async {
                    Json(json!({"data": [{"bodyBatteryValuesArray": [[0, 20], [1, 80]], "bodyBatteryValueDescriptorDTOList": [
                        {"bodyBatteryValueDescriptorIndex": 0, "bodyBatteryValueDescriptorKey": "timestamp"},
                        {"bodyBatteryValueDescriptorIndex": 1, "bodyBatteryValueDescriptorKey": "bodyBatteryLevel"}
                    ]}]}))
                }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn runtime(dir: &std::path::Path, url: String, key: &'static str) -> Arc<Runtime> {
        let m = GarminBridge { http: reqwest::Client::new(), pause: StdDuration::ZERO, fails: Fails::default() };
        let env = move |k: &str| match k {
            "GARMIN_URL" => Some(url.clone()),
            "GARMIN_API_KEY" => Some(key.to_string()),
            "SYNC_FROM" => Some("2025-01-01".into()),
            _ => None,
        };
        Runtime::with_env(Store::open(dir).unwrap(), vec![Arc::new(m)], Box::new(env)).unwrap()
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("runlab-gb-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn detail_defenzivne() {
        let empty = stream_df("garmin-bridge:1", &json!(null)).unwrap();
        assert_eq!(empty.height(), 0);
        assert_eq!(laps_df("garmin-bridge:1", &json!({"lapDTOs": "nic"})).unwrap().height(), 0);
        // čas z directTimestamp, když chybí sumDuration
        let v = json!({"metricDescriptors": [{"metricsIndex": 0, "key": "directTimestamp"}, {"metricsIndex": 1, "key": "directElevation"}],
                       "activityDetailMetrics": [{"metrics": [1000.0, 200.0]}, {"metrics": [4000.0, 201.0]}, {"metrics": [4000.0, 202.0]}]});
        let df = stream_df("garmin-bridge:1", &v).unwrap();
        assert_eq!(runlab_core::web::col_f64(&df, "t"), vec![Some(0.0), Some(3.0)]);
        assert_eq!(runlab_core::web::col_f64(&df, "elevation"), vec![Some(200.0), Some(201.0)]);
        let laps = laps_df("garmin-bridge:1", &json!({"lapDTOs": [{"duration": 100.0}, {"duration": 50.0}]})).unwrap();
        assert_eq!(runlab_core::web::col_f64(&laps, "start_offset_s"), vec![Some(0.0), Some(100.0)]);
        // typ úseku a kadence (#158): chybějící = null, typ velkými písmeny
        let laps = laps_df(
            "garmin-bridge:1",
            &json!({"lapDTOs": [{"intensityType": "interval", "averageRunCadence": 158.4}, {"intensityType": 3}, {}]}),
        )
        .unwrap();
        assert_eq!(runlab_core::web::col_str(&laps, "intensity"), vec!["INTERVAL", "", ""]);
        assert_eq!(runlab_core::web::col_f64(&laps, "avg_cadence"), vec![Some(158.4), None, None]);
    }

    #[test]
    fn parsuje_aktivity_defenzivne() {
        let items = vec![
            json!({"activityId": 1, "startTimeLocal": "2025-03-01 08:00:00", "distance": 5000.0}),
            json!({"activityName": "bez id"}),
            json!({"activityId": 2, "startTimeLocal": "nesmysl"}),
        ];
        let df = activities_df(&items).unwrap();
        assert_eq!(df.height(), 1);
        assert_eq!(runlab_core::web::col_str(&df, "id"), ["garmin-bridge:1"]);
        assert_eq!(runlab_core::web::col_str(&df, "type"), ["other"]);
    }

    #[tokio::test]
    async fn kratky_klic_modul_nezapne() {
        let d = tmp("short");
        let rt = runtime(&d, "http://127.0.0.1:1".into(), "kratky");
        assert!(!rt.is_enabled(SOURCE));
        assert!(matches!(rt.state(SOURCE), runlab_core::runtime::ModuleState::Error(e) if e.contains("32")));
    }

    #[tokio::test]
    async fn joby_ulozi_aktivity_a_zdravi() {
        let d = tmp("sync");
        let rt = runtime(&d, fake_bridge().await, KEY);
        assert!(rt.is_enabled(SOURCE));
        let mut rx = rt.subscribe();

        let r = jobs::run_job(&rt, SOURCE, "aktivity").await;
        assert!(matches!(r, jobs::RunResult::Ok(ref o) if o.records > 0), "{r:?}");
        let acts = rt.store.read(&ACTIVITIES).unwrap().unwrap();
        assert_eq!(runlab_core::web::col_str(&acts, "source")[0], SOURCE);
        assert!(matches!(rx.recv().await.unwrap(), Event::ActivitiesImported { count, .. } if count > 0));

        let r = jobs::run_job(&rt, SOURCE, "zdravi").await;
        assert!(matches!(r, jobs::RunResult::Ok(ref o) if o.records == 30), "{r:?}");
        let h = rt.store.read(&HEALTH_DAILY).unwrap().unwrap();
        assert_eq!(h.height(), 30);
        let hrv: Vec<Option<f64>> = runlab_core::web::col_f64(&h, "hrv_avg");
        assert!(hrv.iter().all(|v| *v == Some(50.0)));
        let rhr = runlab_core::web::col_f64(&h, "rhr");
        assert!(rhr.iter().all(Option::is_none), "chybějící hodnota zůstane null");
        assert!(runlab_core::web::col_f64(&h, "readiness").iter().all(|v| *v == Some(70.0)), "ranní připravenost");
        assert!(runlab_core::web::col_f64(&h, "bb_max").iter().all(|v| *v == Some(80.0)));
        assert!(runlab_core::web::col_f64(&h, "bb_min").iter().all(|v| *v == Some(20.0)));

        // detaily: kola a časová řada k nedávným aktivitám, podruhé už nic
        let r = jobs::run_job(&rt, SOURCE, "detaily").await;
        assert!(matches!(r, jobs::RunResult::Ok(ref o) if o.records > 0), "{r:?}");
        let laps = rt.store.read(&ACTIVITY_LAPS).unwrap().unwrap();
        assert!(laps.height() >= 2);
        let ids = col_str(&laps, "activity_id");
        let st = rt.store.read_stream(&ids[0]).unwrap().unwrap();
        assert_eq!(runlab_core::web::col_f64(&st, "t"), vec![Some(0.0), Some(5.0)], "řádek bez času se zahodí");
        assert_eq!(runlab_core::web::col_f64(&st, "speed"), vec![Some(3.1), None]);
        let r = jobs::run_job(&rt, SOURCE, "detaily").await;
        assert!(matches!(r, jobs::RunResult::Ok(ref o) if o.records == 0), "už staženo: {r:?}");

        // druhý běh zdraví už jen 3 dny
        let r = jobs::run_job(&rt, SOURCE, "zdravi").await;
        assert!(matches!(r, jobs::RunResult::Ok(ref o) if o.records == 3));

        // predikce: maraton 0 se zahodí, druhý běh beze změny nic nezapíše
        let r = jobs::run_job(&rt, SOURCE, "predikce").await;
        assert!(matches!(r, jobs::RunResult::Ok(ref o) if o.records == 3), "{r:?}");
        assert_eq!(latest_profile(&rt).unwrap()["pred_10k"], 3105.0);
        let r = jobs::run_job(&rt, SOURCE, "predikce").await;
        assert!(matches!(r, jobs::RunResult::Ok(ref o) if o.records == 0), "{r:?}");

        // zóny z nastavení Garminu: běžecký profil, podruhé beze změny
        let r = jobs::run_job(&rt, SOURCE, "zony").await;
        assert!(matches!(r, jobs::RunResult::Ok(ref o) if o.records == 1), "{r:?}");
        let g = runlab_core::zones::list_garmin(&rt).unwrap();
        assert_eq!((g[0].1.from, g[0].1.max), ([110.0, 130.0, 144.0, 154.0, 160.0], Some(186.0)));
        assert_eq!(g[0].1.note, "Garmin RUNNING, LACTATE_THRESHOLD");
        let r = jobs::run_job(&rt, SOURCE, "zony").await;
        assert!(matches!(r, jobs::RunResult::Ok(ref o) if o.records == 0), "{r:?}");

        // kalendář: okno se nahradí celé, odebraný trénink zmizí; starší řádky mimo okno zůstanou
        let old = df!("athlete_id" => [DEFAULT_ATHLETE], "workout_id" => ["garmin-cal:1"], "target" => [WATCH_TARGET],
            "date" => ["2020-01-01"], "state" => ["scheduled"]).unwrap();
        rt.store.upsert(&WORKOUT_STATUS, old).unwrap();
        let r = jobs::run_job(&rt, SOURCE, "kalendar").await;
        assert!(matches!(r, jobs::RunResult::Ok(ref o) if o.records == 2), "{r:?}");
        let r = jobs::run_job(&rt, SOURCE, "kalendar").await;
        assert!(matches!(r, jobs::RunResult::Ok(ref o) if o.records == 1), "{r:?}");
        let ws = rt.store.read(&WORKOUT_STATUS).unwrap().unwrap();
        assert_eq!(col_str(&ws, "workout_id"), ["garmin-cal:1", "garmin-cal:501"]);
        assert_eq!(col_str(&ws, "name")[1], "Syntetické intervaly");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn spatny_klic_skonci_chybou_v_job_runs() {
        let d = tmp("badkey");
        let rt = runtime(&d, fake_bridge().await, "jjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjj");
        let r = jobs::run_job(&rt, SOURCE, "aktivity").await;
        assert!(matches!(r, jobs::RunResult::Failed(ref e) if e.contains("401")), "{r:?}");
        let runs = jobs::recent_runs(&rt, 5).unwrap().unwrap();
        assert_eq!(runlab_core::web::col_str(&runs, "result"), ["chyba"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn selhavajici_detail_jde_na_konec_fronty() {
        let d = tmp("fails");
        let rt = runtime(&d, fake_bridge().await, KEY);
        // falešný most: detail aktivit s id končícím 3 selže; 13 je nejnovější
        let acts = df!("id" => ["g:13", "g:14", "g:15"], "athlete_id" => [DEFAULT_ATHLETE; 3], "source" => [SOURCE; 3],
            "external_id" => ["13", "14", "15"], "date" => ["2026-03-03", "2026-03-02", "2026-03-01"],
            "start" => ["2026-03-03 07:00:00", "2026-03-02 07:00:00", "2026-03-01 07:00:00"]).unwrap();
        rt.store.upsert(&ACTIVITIES, acts).unwrap();
        let fails = Fails::default();
        let sc = || client(&reqwest::Client::new(), &rt.config(SOURCE));
        let o = sync_details(rt.clone(), sc(), StdDuration::ZERO, fails.clone()).await.unwrap();
        assert!(o.message.starts_with("detaily aktivit: 2, chyb: 1, zbývá: 1"), "{}", o.message);
        for _ in 0..2 {
            assert!(sync_details(rt.clone(), sc(), StdDuration::ZERO, fails.clone()).await.is_err(), "zbývá jen selhávající");
        }
        // nová aktivita přijde na řadu dřív než selhávající, i když je starší
        let older = df!("id" => ["g:10"], "athlete_id" => [DEFAULT_ATHLETE], "source" => [SOURCE], "external_id" => ["10"],
            "date" => ["2026-02-01"], "start" => ["2026-02-01 07:00:00"]).unwrap();
        rt.store.upsert(&ACTIVITIES, older).unwrap();
        let o = sync_details(rt.clone(), sc(), StdDuration::ZERO, fails.clone()).await.unwrap();
        assert!(rt.store.has_stream("g:10"));
        assert!(o.message.contains("opakovaně selhává: 1"), "{}", o.message);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn po_importu_hned_detaily() {
        let d = tmp("event");
        let rt = runtime(&d, fake_bridge().await, KEY);
        jobs::start(&rt);
        let r = jobs::run_job(&rt, SOURCE, "aktivity").await;
        assert!(matches!(r, jobs::RunResult::Ok(_)), "{r:?}");
        let id = col_str(&rt.store.read(&ACTIVITIES).unwrap().unwrap(), "id")[0].clone();
        for _ in 0..200 {
            if rt.store.has_stream(&id) {
                break;
            }
            tokio::time::sleep(StdDuration::from_millis(20)).await;
        }
        assert!(rt.store.has_stream(&id), "detaily se stáhly hned po importu");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn kalendar_defenzivne() {
        let v = json!({"workoutScheduleList": [
            {"workoutScheduleId": 1, "date": "2026-03-02", "workoutName": "A", "sportTypeKey": "running"},
            {"id": 2, "itemType": "workout", "calendarDate": "2026-03-03T00:00:00", "title": "B", "workout": {"workoutId": 9}},
            {"id": 3, "itemType": "activity", "date": "2026-03-03"},
            {"id": 4, "date": "nevim"},
            {"date": "2026-03-04"}
        ]});
        let items = scheduled(&v);
        assert_eq!(items.len(), 2);
        assert_eq!(items[1], client::Scheduled { schedule_id: "2".into(), workout_id: Some("9".into()), date: "2026-03-03".into(), name: Some("B".into()), sport: None });
        assert!(scheduled(&json!(null)).is_empty());
        assert!(scheduled(&json!({"x": 1})).is_empty());
    }

    #[test]
    fn predikce_z_odpovedi() {
        let today = NaiveDate::from_ymd_opt(2026, 3, 5).unwrap();
        let (day, v) = client::predictions(&json!({"time5K": 1500.0, "time10K": -1}), today).unwrap();
        assert_eq!((day.as_str(), v), ("2026-03-05", vec![("pred_5k", 1500.0)]));
        let arr = json!([{"calendarDate": "2026-03-02", "time5K": 1510.0}, {"calendarDate": "2026-03-04", "time5K": 1495.0}]);
        assert_eq!(client::predictions(&arr, today).unwrap(), ("2026-03-04".into(), vec![("pred_5k", 1495.0)]));
        assert!(client::predictions(&json!(null), today).is_none());
        assert!(client::predictions(&json!({"time5K": 0}), today).is_none());
        // zóny: bez běžeckého profilu výchozí, nestoupající hranice = nic
        let def = json!([{"sport": "DEFAULT", "zone1Floor": 100, "zone2Floor": 120, "zone3Floor": 135, "zone4Floor": 150, "zone5Floor": 160, "maxHeartRateUsed": 150}]);
        assert_eq!(client::hr_zones(&def).unwrap(), ([100.0, 120.0, 135.0, 150.0, 160.0], None, "Garmin DEFAULT, ?".into()));
        assert!(client::hr_zones(&json!([{"sport": "RUNNING", "zone1Floor": 100, "zone2Floor": 90}])).is_none());
        assert!(client::hr_zones(&json!({"error": 1})).is_none());
        let a = activities_df(&[json!({"activityId": 1, "startTimeLocal": "2026-03-01 07:00:00", "vO2MaxValue": 52.0})]).unwrap();
        assert_eq!(runlab_core::web::col_f64(&a, "vo2max"), vec![Some(52.0)]);
    }

    /// Falešný most s kalendářem v paměti: zápisy tréninků, naplánování, push.
    async fn push_bridge() -> (String, Arc<Mutex<Vec<serde_json::Value>>>, Arc<std::sync::atomic::AtomicUsize>) {
        use axum::{extract::Path as P, routing::{post, put}};
        let cal: Arc<Mutex<Vec<serde_json::Value>>> = Arc::default();
        let pushes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let workouts: Arc<Mutex<HashMap<i64, serde_json::Value>>> = Arc::default();
        let (c1, c2, c3, w1, w2, w3, p1) = (cal.clone(), cal.clone(), cal.clone(), workouts.clone(), workouts.clone(), workouts.clone(), pushes.clone());
        let app = Router::new()
            .route("/calendar", get(move || { let c = c1.clone(); async move { Json(json!({"data": *c.lock().unwrap()})) } }))
            .route("/devices", get(|| async { Json(json!({"data": [{"deviceId": 42, "productDisplayName": "Syntetické hodinky"}]})) }))
            .route("/workouts", post(move |Json(b): Json<serde_json::Value>| { let w = w1.clone(); async move {
                assert_eq!(b["sportType"]["sportTypeKey"], "running");
                let mut w = w.lock().unwrap();
                let id = 900 + w.len() as i64;
                w.insert(id, b);
                Json(json!({"data": {"workoutId": id}}))
            } }))
            .route("/workouts/{id}", put(move |P(id): P<i64>, Json(b): Json<serde_json::Value>| { let (w, c) = (w2.clone(), c2.clone()); async move {
                w.lock().unwrap().insert(id, b.clone());
                for e in c.lock().unwrap().iter_mut().filter(|e| e["workout"]["workoutId"] == id) {
                    e["workout"]["description"] = b["description"].clone();
                }
                Json(json!({"data": {}}))
            } }))
            .route("/workouts/{id}/schedule", post(move |P(id): P<i64>, Json(b): Json<serde_json::Value>| { let (w, c) = (w3.clone(), c3.clone()); async move {
                let desc = w.lock().unwrap()[&id]["description"].clone();
                let mut c = c.lock().unwrap();
                let sid = 5000 + c.len() as i64;
                c.push(json!({"workoutScheduleId": sid, "calendarDate": b["date"], "workout": {"workoutId": id, "description": desc}}));
                Json(json!({"data": {"workoutScheduleId": sid}}))
            } }))
            .route("/workouts/{id}/push", post(move |Json(b): Json<serde_json::Value>| { let p = p1.clone(); async move {
                assert_eq!(b["deviceId"], 42);
                p.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Json(json!({"data": {}}))
            } }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://{addr}"), cal, pushes)
    }

    #[tokio::test]
    async fn odeslani_do_hodinek() {
        use polars::prelude::{col, lit, IntoLazy};
        use runlab_core::schema::{PLAN_ENTRIES, WORKOUTS};
        let dir = tmp("push");
        let (url, cal, pushes) = push_bridge().await;
        let rt = runtime(&dir, url, KEY);
        let d1 = (Local::now().date_naive() + Duration::days(2)).to_string();
        let d2 = (Local::now().date_naive() + Duration::days(3)).to_string();
        let today = Local::now().date_naive().to_string();
        let plan = df!("id" => ["sheet:a", "sheet:b", "sheet:c"], "athlete_id" => [1i64; 3], "source" => ["sheet"; 3],
            "external_id" => [d1.as_str(), d2.as_str(), today.as_str()], "date" => [d1.as_str(), d2.as_str(), today.as_str()],
            "text" => ["Volný běh 10km", "Fartlek nejasný", "Volný běh 5km"], "status" => ["planned"; 3]).unwrap();
        rt.store.upsert(&PLAN_ENTRIES, plan).unwrap();
        let steps = r#"[{"kind":"interval","end":"distance","meters":10000.0,"note":"Z2"}]"#;
        let wo = |h: &str| df!("id" => ["plan-parser:sheet:a", "plan-parser:sheet:b", "plan-parser:sheet:c"], "athlete_id" => [1i64; 3],
            "source" => ["plan-parser"; 3], "plan_entry_id" => ["sheet:a", "sheet:b", "sheet:c"], "name" => ["Volný běh 10 km", "", "Volný běh 5 km"],
            "steps_json" => [steps, "[]", steps], "status" => ["ok", "review", "ok"], "reason" => ["", "nerozumím", ""], "plan_hash" => [h, "x", "y"]).unwrap();
        rt.store.upsert(&WORKOUTS, wo("h1")).unwrap();
        let sc = || client(&reqwest::Client::new(), &rt.config(SOURCE));

        // nasucho: nic se nezapíše, jen stav pending
        let o = sync_push(rt.clone(), sc(), "nasucho".into(), None).await.unwrap();
        assert!(o.message.starts_with("nasucho: vytvořit 1, přepsat 0") && o.message.contains("ke kontrole 1"), "{}", o.message);
        assert!(cal.lock().unwrap().is_empty());
        let ws = rt.store.read(&WORKOUT_STATUS).unwrap().unwrap();
        assert_eq!(col_str(&ws, "state"), ["pending"]);
        assert_eq!(col_str(&ws, "error"), ["nasucho: vytvořit"]);

        // zápis: vytvoří, naplánuje, pošle do hodinek (jediné zařízení z /devices); dnešek se nemění
        let o = sync_push(rt.clone(), sc(), "zapisovat".into(), None).await.unwrap();
        assert_eq!(o.records, 1, "{}", o.message);
        {
            let c = cal.lock().unwrap();
            assert_eq!(c.len(), 1);
            assert_eq!(c[0]["calendarDate"], d1.as_str());
            let desc = c[0]["workout"]["description"].as_str().unwrap();
            assert!(desc.starts_with("Volný běh 10km\n\n#r ") && desc.ends_with(&d1), "{desc}");
        }
        assert_eq!(pushes.load(std::sync::atomic::Ordering::Relaxed), 1);
        let ws = rt.store.read(&WORKOUT_STATUS).unwrap().unwrap().lazy().filter(col("workout_id").eq(lit("plan-parser:sheet:a"))).collect().unwrap();
        assert_eq!((col_str(&ws, "state"), col_str(&ws, "external_id")), (vec!["sent".to_string()], vec!["900".to_string()]));

        // podruhé beze změny, po změně plánu přepsat (žádný nový trénink)
        let o = sync_push(rt.clone(), sc(), "zapisovat".into(), None).await.unwrap();
        assert!(o.message.contains("beze změny 1"), "{}", o.message);
        rt.store.upsert(&WORKOUTS, wo("h2")).unwrap();
        let o = sync_push(rt.clone(), sc(), "zapisovat".into(), Some(42)).await.unwrap();
        assert!(o.message.starts_with("vytvořit 0, přepsat 1"), "{}", o.message);
        assert_eq!(cal.lock().unwrap().len(), 1);
        assert_eq!(sync_push(rt.clone(), sc(), "vypnuto".into(), None).await.unwrap().records, 0);
        assert!(sync_push(rt.clone(), sc(), "cokoli".into(), None).await.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zavody_z_garminu() {
        let v = json!([
            {"id": 1, "eventName": "Půlmaraton", "date": "2027-04-04", "race": true, "location": "Praha",
             "completionTarget": {"value": 21.0975, "unit": "kilometer", "unitType": "distance"},
             "eventCustomization": {"customGoal": {"value": 6300.0, "unit": "second", "unitType": "time"}, "isPrimaryEvent": true}},
            {"id": 2, "eventName": "Cíl: 1000 km", "date": "2027-12-31", "race": false},
            {"id": "3", "title": "Míle", "date": "2027-06-01T09:00:00", "completionTarget": {"value": 1, "unit": "mile"}},
            {"eventName": "bez id", "date": "2027-06-02"},
            {"id": 5, "eventName": "Divné datum", "date": "brzy"}
        ]);
        let e = client::race_events(&v);
        assert_eq!(e.len(), 2);
        assert_eq!((e[0].distance_m, e[0].goal_time_s, e[0].primary, e[0].location.as_deref()), (Some(21097.5), Some(6300.0), true, Some("Praha")));
        assert_eq!((e[1].id.as_str(), e[1].date.as_str(), e[1].name.as_str(), e[1].distance_m), ("3", "2027-06-01", "Míle", Some(1609.344)));
    }

    #[tokio::test]
    async fn zavody_job() {
        use axum::routing::get;
        let app = Router::new().route(
            "/events",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                let start = NaiveDate::parse_from_str(&q["start"], "%Y-%m-%d").unwrap();
                let today = Local::now().date_naive();
                let d = if start > today { today + Duration::days(30) } else { today - Duration::days(30) };
                Json(json!({"data": [{"id": if start > today { 2 } else { 1 }, "eventName": "Syntetický závod", "date": d.to_string(),
                    "completionTarget": {"value": 10, "unit": "kilometer"}}]}))
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let dir = tmp("zavody");
        let rt = runtime(&dir, format!("http://{addr}"), KEY);
        // starý závod z Garminu, který už v Garminu není, zmizí; ruční zůstane
        let old = df!("id" => ["garmin-bridge:9", "manual:m"], "athlete_id" => [1i64; 2], "source" => [SOURCE, "manual"],
            "date" => [(Local::now().date_naive() + Duration::days(5)).to_string(), "2027-01-01".to_string()], "name" => ["Zrušený", "Ruční"]).unwrap();
        rt.store.upsert(&RACES, old).unwrap();
        let o = sync_races(rt.clone(), client(&reqwest::Client::new(), &rt.config(SOURCE))).await.unwrap();
        assert_eq!(o.records, 2, "{}", o.message);
        assert!(o.message.contains("nejbližší"), "{}", o.message);
        let r = rt.store.read(&RACES).unwrap().unwrap();
        let mut names = col_str(&r, "name");
        names.sort();
        assert_eq!(names, ["Ruční", "Syntetický závod", "Syntetický závod"]);
        assert_eq!(col_f64(&r, "distance_m").iter().flatten().copied().collect::<Vec<_>>(), [10000.0, 10000.0]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
