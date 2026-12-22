use anyhow::Result;
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{Html, Json},
    routing::get,
    Router,
};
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
use std::{collections::HashMap, path::PathBuf, sync::Arc};

struct App {
    rt: Arc<Runtime>,
}

type Shared = Arc<App>;

/// Moduly zkompilované do aplikace (cargo features `mod-*`); zapínají se a nastavují na stránce Moduly.
#[allow(unused_mut, clippy::vec_init_then_push)]
fn modules() -> Result<Vec<Arc<dyn Module>>> {
    let mut m: Vec<Arc<dyn Module>> = Vec::new();
    #[cfg(feature = "mod-garmin-bridge")]
    m.push(Arc::new(runlab_mod_garmin_bridge::GarminBridge::new()?));
    #[cfg(feature = "mod-activity-map")]
    m.push(Arc::new(runlab_mod_activity_map::ActivityMap::new()?));
    #[cfg(feature = "mod-sheet")]
    m.push(Arc::new(runlab_mod_sheet::Sheet));
    #[cfg(feature = "mod-progress")]
    m.push(Arc::new(runlab_mod_progress::Progress));
    #[cfg(feature = "mod-readiness")]
    m.push(Arc::new(runlab_mod_readiness::Readiness));
    #[cfg(feature = "mod-race-prep")]
    m.push(Arc::new(runlab_mod_race_prep::RacePrep));
    #[cfg(feature = "mod-costs")]
    m.push(Arc::new(runlab_mod_costs::Costs));
    Ok(m)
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

fn activities_table(df: &DataFrame, limit: usize) -> String {
    let df = df
        .clone()
        .lazy()
        .sort(["start"], SortMultipleOptions::default().with_order_descending(true))
        .limit(limit as u32)
        .collect()
        .unwrap_or_default();
    let (id, start, name, typ) = (col_str(&df, "id"), col_str(&df, "start"), col_str(&df, "name"), col_str(&df, "type"));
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
            "<tr><td>{}</td><td class=\"l\"><a href=\"/aktivity/{}\">{}</a></td><td class=\"l mut\">{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(start[i].get(..16).unwrap_or(&start[i])),
            esc(&id[i]),
            esc(if name[i].is_empty() { "(bez názvu)" } else { &name[i] }),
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
    let body = if runlab_core::auth::may("activities:write") {
        format!("<p><a href=\"/aktivity/nova\">+ Zapsat aktivitu ručně</a></p>{body}")
    } else {
        body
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

/// `runlab healthcheck`: pro HEALTHCHECK v Dockerfile (obraz nemá curl). Zeptá se vlastního `/health`.
fn healthcheck() -> Result<()> {
    use std::io::{Read, Write};
    let bind = std::env::var("BIND").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let port = bind.rsplit(':').next().unwrap_or("8080");
    let mut s = std::net::TcpStream::connect(format!("127.0.0.1:{port}"))?;
    s.set_read_timeout(Some(std::time::Duration::from_secs(4)))?;
    s.write_all(b"GET /health HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
    let mut resp = String::new();
    s.read_to_string(&mut resp)?;
    anyhow::ensure!(resp.starts_with("HTTP/1.0 200") || resp.starts_with("HTTP/1.1 200"), "neočekávaná odpověď");
    Ok(())
}

fn data_dir() -> PathBuf {
    PathBuf::from(std::env::var("RUNLAB_DATA").unwrap_or_else(|_| "./data".into()))
}

/// `runlab admin reset-password <jméno>`: obnova přístupu z terminálu kontejneru (BLUEPRINT kap. 6.3).
fn admin(args: &[String]) -> Result<()> {
    match args {
        [cmd, name] if cmd == "reset-password" => {
            let auth = runlab_core::auth::Auth::open(&data_dir().join("auth"))?;
            let pw = auth.reset_password(name)?;
            println!("Nové heslo pro {name}: {pw}");
            println!("Všechna jeho přihlášení byla zrušena. Po přihlášení si heslo změň na stránce Účet.");
            Ok(())
        }
        [cmd, name] if cmd == "disable-2fa" => {
            let auth = runlab_core::auth::Auth::open(&data_dir().join("auth"))?;
            auth.totp_disable(name, None)?;
            println!("Druhý faktor uživatele {name} je vypnutý (ztracený telefon). Znovu ho zapne na stránce Účet.");
            Ok(())
        }
        [cmd] if cmd == "users" => {
            let auth = runlab_core::auth::Auth::open(&data_dir().join("auth"))?;
            for u in auth.users()? {
                let state = if !u.active { "zablokovaný" } else if u.locked() { "dočasně zamčený" } else { "aktivní" };
                println!("{}\t{}\t{state}\t2FA: {}", u.name, u.role.as_str(), if u.has_totp() { "ano" } else { "ne" });
            }
            Ok(())
        }
        _ => anyhow::bail!("použití: runlab admin reset-password <jméno> | disable-2fa <jméno> | users"),
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("healthcheck") => healthcheck(),
        Some("admin") => admin(&args[1..]),
        _ => serve(),
    }
}

/// Adresář se sestavenou webovou aplikací (`web/dist`); v obrazu `/usr/share/runlab/web`.
fn web_dir(env: &HashMap<String, String>) -> PathBuf {
    PathBuf::from(env.get("RUNLAB_WEB").cloned().unwrap_or_else(|| "web/dist".into()))
}

#[tokio::main]
async fn serve() -> Result<()> {
    tracing_subscriber::fmt::init();
    let env: HashMap<String, String> = std::env::vars().collect();
    let data = data_dir();
    let app = Arc::new(App { rt: Runtime::new(Store::open(&data)?, modules()?)? });
    let auth = runlab_core::auth::Auth::open(&data.join("auth"))?;
    if let Some(code) = auth.setup_code() {
        tracing::warn!("první spuštění: na /prvni-spusteni vytvoř správce, jednorázový kód: {code}");
    }
    for m in app.rt.modules() {
        let id = m.manifest().id;
        if let runlab_core::runtime::ModuleState::Error(e) = app.rt.state(id) {
            tracing::warn!("modul {id} je zapnutý, ale nefunguje: {e}");
        }
    }

    // plánovač jobů modulů (synchronizace apod.) a doručování událostí
    runlab_core::jobs::start(&app.rt);

    let router = Router::new()
        .route("/", get(index))
        .route("/activities", get(activities))
        .route("/api/volume", get(api_volume))
        .route("/health", get(|| async { "ok" }))
        .with_state(app.clone())
        .merge(app.rt.router())
        // nová webová aplikace pod /app a její JSON API (#75)
        .merge(runlab_core::api::router(app.rt.clone(), web_dir(&env)));
    // celá aplikace za přihlášením (jen /health, /login a /prvni-spusteni jsou veřejné)
    let rt = app.rt.clone();
    let router = runlab_core::auth::protect(auth, Arc::new(move |t: &str, b: String| rt.page(t, b)), router);
    let addr = env.get("BIND").cloned().unwrap_or_else(|| "0.0.0.0:8080".into());
    tracing::info!("poslouchám na {addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router.into_make_service_with_connect_info::<std::net::SocketAddr>()).await?;
    Ok(())
}
