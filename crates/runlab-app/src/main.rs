use anyhow::Result;
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::Json,
    routing::get,
    Router,
};
use polars::prelude::*;
use runlab_core::{
    activities,
    module::Module,
    runtime::Runtime,
    schema::ACTIVITIES,
    store::Store,
    web::{col_f64, col_str},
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
    #[cfg(feature = "mod-body")]
    m.push(Arc::new(runlab_mod_body::Body));
    #[cfg(feature = "mod-plan-parser")]
    m.push(Arc::new(runlab_mod_plan_parser::PlanParser));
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

    /// Aktivity bez duplicit z více zdrojů.
    fn activities(&self) -> anyhow::Result<Option<DataFrame>> {
        Ok(match self.store().read(&ACTIVITIES)? {
            Some(df) => Some(activities::dedupe(&df, &strs(&self.trust()))?),
            None => None,
        })
    }
}

fn ise<E: std::fmt::Display>(e: E) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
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
        .route("/api/volume", get(api_volume))
        .route("/health", get(|| async { "ok" }))
        .with_state(app.clone())
        .merge(app.rt.router())
        // webová aplikace pod /app a její JSON API (#75); staré adresy stránek do ní přesměrují (#81)
        .merge(runlab_core::api::router(app.rt.clone(), web_dir(&env)))
        .layer(axum::middleware::from_fn(runlab_core::api::legacy_redirect));
    // celá aplikace za přihlášením (jen /health, /login a /prvni-spusteni jsou veřejné)
    let router = runlab_core::auth::protect(auth, router);
    let addr = env.get("BIND").cloned().unwrap_or_else(|| "0.0.0.0:8080".into());
    tracing::info!("poslouchám na {addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router.into_make_service_with_connect_info::<std::net::SocketAddr>()).await?;
    Ok(())
}
