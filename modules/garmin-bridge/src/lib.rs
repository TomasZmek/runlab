//! Modul `garmin-bridge`: aktivity a denní zdraví z Garmin Connect přes Python most.
//!
//! Most (services/garmin-bridge) drží jediné přihlášení ke Garminu; modul ho jen volá,
//! data převádí do kanonických tabulek a ukládá pod zdrojem `garmin-bridge`.
mod client;

pub use client::{activities_df, laps_df, stream_df, Garmin, SOURCE};

use anyhow::Result;
use chrono::{Duration, Local, NaiveDate};
use runlab_core::{
    jobs::{Event, JobOutcome, JobSpec},
    module::{Capability, ConfigField, Manifest, Module, ModuleConfig},
    runtime::Runtime,
    schema::{ACTIVITIES, ACTIVITY_LAPS, HEALTH_DAILY},
    web::col_str,
};
use std::{sync::Arc, time::Duration as StdDuration};

/// Most odmítá kratší klíč (viz services/garmin-bridge/server.py).
const MIN_KEY_LEN: usize = 32;
const INTERVAL: StdDuration = StdDuration::from_secs(30 * 60);

static MANIFEST: Manifest = Manifest {
    id: SOURCE,
    name: "Garmin (Python most)",
    description: "Aktivity a denní zdraví z Garmin Connect přes službu garmin-connect (knihovna garminconnect).",
    version: 1,
    capabilities: &[Capability::ActivitySource, Capability::HealthSource],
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
    ],
    permissions: &["garmin:sync"],
    nav: &[],
    default_enabled: true,
};

pub struct GarminBridge {
    http: reqwest::Client,
    /// Pauza mezi dny zdraví, ať most (a Garmin) nezahltíme.
    pause: StdDuration,
}

impl GarminBridge {
    pub fn new() -> Result<Self> {
        Ok(GarminBridge { http: reqwest::Client::builder().timeout(StdDuration::from_secs(120)).build()?, pause: StdDuration::from_millis(300) })
    }

}

fn client(http: &reqwest::Client, cfg: &ModuleConfig) -> Garmin {
    Garmin {
        base: cfg.get("url").unwrap_or_default().trim_end_matches('/').to_string(),
        key: cfg.get("api_key").unwrap_or_default().to_string(),
        http: http.clone(),
    }
}

/// Aktivity: první běh stáhne historii (od `sync_from`, jinak rok zpět), další jen posledních 14 dní.
async fn sync_activities(rt: Arc<Runtime>, sc: Garmin) -> Result<JobOutcome> {
    let today = Local::now().date_naive();
    let from = if rt.store.exists(&ACTIVITIES) {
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
const DETAILS_PER_RUN: usize = 10;
/// Jak daleko zpět se detaily doplňují.
const DETAILS_DAYS: i64 = 90;

/// Kola a časové řady k aktivitám z Garminu, které je ještě nemají (nejnovější první).
/// Zapsaná řada (i prázdná) značí „staženo“, takže se aktivita nestahuje znovu.
async fn sync_details(rt: Arc<Runtime>, sc: Garmin, pause: StdDuration) -> Result<JobOutcome> {
    let Some(df) = rt.store.read(&ACTIVITIES)? else {
        return Ok(JobOutcome { records: 0, message: "zatím žádné aktivity".into() });
    };
    let from = (Local::now().date_naive() - Duration::days(DETAILS_DAYS)).to_string();
    use polars::prelude::*;
    let df = df
        .lazy()
        .filter(col("source").eq(lit(SOURCE)).and(col("date").gt_eq(lit(from))))
        .sort(["start"], SortMultipleOptions::default().with_order_descending(true))
        .collect()?;
    let todo: Vec<(String, String)> = col_str(&df, "id")
        .into_iter()
        .zip(col_str(&df, "external_id"))
        .filter(|(id, _)| !rt.store.has_stream(id))
        .take(DETAILS_PER_RUN)
        .collect();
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
                last_err = format!("{id}: {e:#}");
            }
        }
        tokio::time::sleep(pause).await;
    }
    if ok == 0 && failed > 0 {
        anyhow::bail!("žádný detail aktivity se nepodařilo stáhnout ({failed} chyb, poslední {last_err})");
    }
    let err = if failed > 0 { format!(", poslední chyba {last_err}") } else { String::new() };
    Ok(JobOutcome { records: ok as i64, message: format!("detaily aktivit: {ok}, chyb: {failed}{err}") })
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

    fn jobs(&self) -> Vec<JobSpec> {
        let (http, http2, http3, pause) = (self.http.clone(), self.http.clone(), self.http.clone(), self.pause);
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
                sync_details(rt, sc, pause)
            }),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::Query, http::HeaderMap, routing::get, Json, Router};
    use runlab_core::{jobs, store::Store};
    use serde_json::json;
    use std::collections::HashMap;

    const KEY: &str = "kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk";

    /// Falešný most se syntetickými daty: kontroluje Bearer klíč a balí odpověď do `{data}`.
    async fn fake_bridge() -> String {
        fn auth(h: &HeaderMap) -> bool {
            h.get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {KEY}"))
        }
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
            .route("/wellness/hrv", get(|| async { Json(json!({"data": {"hrvSummary": {"lastNightAvg": 50.0}}})) }))
            .route("/wellness/rhr", get(|| async { Json(json!({"data": null})) }))
            .route("/wellness/sleep", get(|| async { Json(json!({"data": {"dailySleepDTO": {"sleepTimeSeconds": 27000.0}}})) }))
            .route("/wellness/readiness", get(|| async { Json(json!({"data": [{"score": 70.0}]})) }))
            .route("/wellness/body-battery", get(|| async { Json(json!({"data": [{"bodyBatteryValuesArray": [[0, 20.0], [1, 80.0]]}]})) }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn runtime(dir: &std::path::Path, url: String, key: &'static str) -> Arc<Runtime> {
        let m = GarminBridge { http: reqwest::Client::new(), pause: StdDuration::ZERO };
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
}
