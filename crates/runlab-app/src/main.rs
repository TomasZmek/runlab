mod sync;

use anyhow::Result;
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{Html, IntoResponse, Json},
    routing::{get, post},
    Router,
};
use chrono::{Duration, Local, NaiveDate};
use polars::prelude::*;
use runlab_core::{
    activities, health,
    module::Module,
    runtime::Runtime,
    schema::{ACTIVITIES, HEALTH_DAILY},
    store::Store,
    web::{bars_svg, col_f64, col_str, esc, hms, num, pace},
};
use serde::Deserialize;
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration as StdDuration};
use sync::Garmin;

struct App {
    sc: Garmin,
    rt: Arc<Runtime>,
    lock: tokio::sync::Mutex<()>,
}

type Shared = Arc<App>;

/// Moduly zkompilované do aplikace; zapínají se na stránce Moduly. Garmin přibude v #10.
fn modules() -> Vec<Arc<dyn Module>> {
    vec![]
}

fn strs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

impl App {
    fn store(&self) -> &Store {
        &self.rt.store
    }

    fn trust(&self) -> Vec<String> {
        self.rt.trust()
    }

    fn page(&self, title: &str, body: String) -> Html<String> {
        self.rt.page(title, body)
    }

    /// Aktivity bez duplicit z více zdrojů.
    fn activities(&self) -> anyhow::Result<Option<DataFrame>> {
        Ok(match self.store().read(&ACTIVITIES)? {
            Some(df) => Some(activities::dedupe(&df, &strs(&self.trust()))?),
            None => None,
        })
    }

    /// Denní zdraví, jeden zdroj na den.
    fn health(&self) -> anyhow::Result<Option<DataFrame>> {
        Ok(match self.store().read(&HEALTH_DAILY)? {
            Some(df) => Some(health::by_trust(&df, &strs(&self.trust()))?),
            None => None,
        })
    }
}

/// Jedna synchronizace: první běh stáhne historii, další jen posledních 14 dní.
async fn run_sync(app: &App) -> Result<String> {
    let _g = app.lock.lock().await;
    let today = Local::now().date_naive();
    let first = !app.store().exists(&ACTIVITIES);
    let from = if first {
        std::env::var("SYNC_FROM")
            .ok()
            .and_then(|s| NaiveDate::parse_from_str(&s, "%Y-%m-%d").ok())
            .unwrap_or_else(|| today - Duration::days(365))
    } else {
        today - Duration::days(14)
    };
    let acts = sync::fetch_activities(&app.sc, from, today).await?;
    let n = acts.height();
    app.store().upsert(&ACTIVITIES, acts)?;

    let wdays = if app.store().exists(&HEALTH_DAILY) { 3 } else { 30 };
    let mut wn = 0;
    for i in 0..wdays {
        let day = today - Duration::days(i);
        if let Ok(df) = sync::fetch_wellness_day(&app.sc, day).await {
            app.store().upsert(&HEALTH_DAILY, df)?;
            wn += 1;
        }
        tokio::time::sleep(StdDuration::from_millis(300)).await;
    }
    Ok(format!("aktivity: {n}, dny zdraví: {wn}"))
}

fn activities_table(df: &DataFrame, limit: usize) -> String {
    let df = df
        .clone()
        .lazy()
        .sort(["start"], SortMultipleOptions::default().with_order_descending(true))
        .limit(limit as u32)
        .collect()
        .unwrap_or_default();
    let (start, name, typ) = (col_str(&df, "start"), col_str(&df, "name"), col_str(&df, "type"));
    let (dist, dur, spd, hr, elev) = (
        col_f64(&df, "distance_m"),
        col_f64(&df, "duration_s"),
        col_f64(&df, "avg_speed"),
        col_f64(&df, "avg_hr"),
        col_f64(&df, "elevation_m"),
    );
    let mut t = String::from(
        "<table><tr><th>Datum</th><th class=\"l\">Název</th><th class=\"l\">Typ</th><th>km</th><th>čas</th><th>tempo</th><th>tep</th><th>↑ m</th></tr>",
    );
    for i in 0..df.height() {
        t += &format!(
            "<tr><td>{}</td><td class=\"l\">{}</td><td class=\"l mut\">{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(start[i].get(..16).unwrap_or(&start[i])),
            esc(&name[i]),
            esc(&typ[i]),
            num(dist[i].map(|d| d / 1000.0), 2),
            hms(dur[i]),
            pace(spd[i]),
            num(hr[i], 0),
            num(elev[i], 0)
        );
    }
    t + "</table>"
}

type Resp = Result<Html<String>, (StatusCode, String)>;
fn ise<E: std::fmt::Display>(e: E) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

// ---------- routy ----------
async fn index(State(app): State<Shared>) -> Resp {
    let Some(acts) = app.activities().map_err(ise)? else {
        return Ok(app.page("Přehled", "<p>Zatím žádná data. Klikni na Synchronizovat.</p>".into()));
    };
    let weeks = activities::volume(&acts, "week").map_err(ise)?;
    let months = activities::volume(&acts, "month").map_err(ise)?;
    let take = |df: &DataFrame, n: usize| {
        let h = df.height();
        df.slice(h.saturating_sub(n) as i64, n)
    };
    let w = take(&weeks, 16);
    let wl = col_str(&w, "week");
    let wk = col_f64(&w, "km");

    let mut body = String::from("<h2>Týdenní objem (km, posledních 16 týdnů)</h2>");
    body += &bars_svg(&wl, &wk);

    body += "<h2>Měsíce</h2><table><tr><th>Měsíc</th><th>km</th><th>hodiny</th><th>běhy</th><th>prům. tep</th><th>nejdelší km</th></tr>";
    let m = take(&months, 12);
    let (ml, mk, mh, mr, ma, mlong) = (
        col_str(&m, "month"),
        col_f64(&m, "km"),
        col_f64(&m, "hours"),
        col_f64(&m, "runs"),
        col_f64(&m, "avg_hr"),
        col_f64(&m, "longest_m"),
    );
    for i in (0..m.height()).rev() {
        body += &format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(&ml[i]),
            num(mk[i], 1),
            num(mh[i], 1),
            num(mr[i], 0),
            num(ma[i], 0),
            num(mlong[i].map(|x| x / 1000.0), 1)
        );
    }
    body += "</table>";

    if let Some(wel) = app.health().map_err(ise)? {
        let wel = wel
            .lazy()
            .sort(["date"], SortMultipleOptions::default().with_order_descending(true))
            .limit(14)
            .collect()
            .map_err(ise)?;
        let d = col_str(&wel, "date");
        let (hrv, rhr, sl, sc, rd, bmax, bmin) = (
            col_f64(&wel, "hrv_avg"),
            col_f64(&wel, "rhr"),
            col_f64(&wel, "sleep_s"),
            col_f64(&wel, "sleep_score"),
            col_f64(&wel, "readiness"),
            col_f64(&wel, "bb_max"),
            col_f64(&wel, "bb_min"),
        );
        body += "<h2>Zdraví a regenerace</h2><table><tr><th>Den</th><th>HRV</th><th>klid. tep</th><th>spánek</th><th>skóre</th><th>připravenost</th><th>body battery</th></tr>";
        for i in 0..wel.height() {
            body += &format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}–{}</td></tr>",
                esc(&d[i]),
                num(hrv[i], 0),
                num(rhr[i], 0),
                hms(sl[i]),
                num(sc[i], 0),
                num(rd[i], 0),
                num(bmin[i], 0),
                num(bmax[i], 0)
            );
        }
        body += "</table>";
    }

    for w in app.rt.widgets() {
        body += &format!("<h2>{}</h2>{}", esc(&w.title), w.html);
    }

    body += "<h2>Poslední aktivity</h2>";
    body += &activities_table(&acts, 10);
    Ok(app.page("Přehled", body))
}

async fn activities(State(app): State<Shared>) -> Resp {
    let body = match app.activities().map_err(ise)? {
        Some(a) => format!("<h2>Aktivity</h2>{}", activities_table(&a, 300)),
        None => "<p>Zatím žádná data.</p>".into(),
    };
    Ok(app.page("Aktivity", body))
}

#[derive(Deserialize)]
struct VolQ {
    period: Option<String>,
}

async fn api_volume(State(app): State<Shared>, Query(q): Query<VolQ>) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let period = match q.period.as_deref() {
        Some("month") => "month",
        _ => "week",
    };
    let acts = app.activities().map_err(ise)?.ok_or((StatusCode::NOT_FOUND, "bez dat".into()))?;
    let v = activities::volume(&acts, period).map_err(ise)?;
    let labels = col_str(&v, period);
    let (km, h, runs) = (col_f64(&v, "km"), col_f64(&v, "hours"), col_f64(&v, "runs"));
    let rows: Vec<_> = (0..v.height())
        .map(|i| serde_json::json!({ "period": labels[i], "km": km[i], "hours": h[i], "runs": runs[i] }))
        .collect();
    Ok(Json(serde_json::json!(rows)))
}

async fn post_sync(State(app): State<Shared>) -> impl IntoResponse {
    match run_sync(&app).await {
        Ok(m) => (StatusCode::OK, Html(format!("<p>Hotovo: {}</p><a href=\"/\">Zpět</a>", esc(&m)))).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("Synchronizace selhala: {e:#}")).into_response(),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    let env: HashMap<String, String> = std::env::vars().collect();
    let data = PathBuf::from(env.get("RUNLAB_DATA").map(String::as_str).unwrap_or("./data"));
    if env.get("GARMIN_API_KEY").is_none_or(|k| k.len() < 32) {
        tracing::warn!("GARMIN_API_KEY chybí nebo je kratší než 32 znaků, Garmin most požadavky odmítne");
    }
    let app = Arc::new(App {
        sc: Garmin {
            base: env.get("GARMIN_URL").cloned().unwrap_or_else(|| "http://garmin-connect:8000".into()),
            key: env.get("GARMIN_API_KEY").cloned().unwrap_or_default(),
            http: reqwest::Client::builder().timeout(StdDuration::from_secs(120)).build()?,
        },
        rt: Runtime::new(Store::open(&data)?, modules())?,
        lock: tokio::sync::Mutex::new(()),
    });

    // plánovač jobů modulů a doručování událostí (#9)
    runlab_core::jobs::start(&app.rt);

    // synchronizace na pozadí každých 30 minut (do #10, pak ji převezme job modulu garmin-bridge)
    let bg = app.clone();
    tokio::spawn(async move {
        loop {
            match run_sync(&bg).await {
                Ok(m) => tracing::info!("sync ok: {m}"),
                Err(e) => tracing::warn!("sync selhal: {e:#}"),
            }
            tokio::time::sleep(StdDuration::from_secs(1800)).await;
        }
    });

    let router = Router::new()
        .route("/", get(index))
        .route("/activities", get(activities))
        .route("/api/volume", get(api_volume))
        .route("/sync", post(post_sync))
        .route("/health", get(|| async { "ok" }))
        .with_state(app.clone())
        .merge(app.rt.router());
    let addr = env.get("BIND").cloned().unwrap_or_else(|| "0.0.0.0:8080".into());
    tracing::info!("poslouchám na {addr}");
    axum::serve(tokio::net::TcpListener::bind(addr).await?, router).await?;
    Ok(())
}
