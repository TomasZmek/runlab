//! JSON API správy pro webovou aplikaci (#80): moduly, joby a seznam oprávnění pro tokeny (#116).
//!
//! Oprávnění jsou stejná jako u starých stránek `/moduly` a `/joby`
//! (`modules:read` / `modules:manage`, `jobs:read` / `jobs:run`).
use crate::{
    audit::audit,
    auth::may,
    jobs,
    runtime::{ModuleState, Runtime},
    web::{col_f64, col_str},
};
use axum::{
    extract::{Path as UrlPath, State},
    http::StatusCode,
    response::{IntoResponse, Json, Response},
    routing::{get, post},
    Router,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::Arc};

pub fn router(rt: Arc<Runtime>) -> Router {
    Router::new()
        .route("/api/v1/moduly", get(modules))
        .route("/api/v1/moduly/duvera", post(save_trust))
        .route("/api/v1/moduly/{id}/zapnout", post(enable))
        .route("/api/v1/moduly/{id}/vypnout", post(disable))
        .route("/api/v1/moduly/{id}/nastaveni", post(save_config))
        .route("/api/v1/tokeny/opravneni", get(permissions))
        .route("/api/v1/joby", get(jobs_list))
        .route("/api/v1/joby/{module}/{job}", post(run_job))
        .with_state(rt)
}

fn bad(msg: String) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response()
}

#[derive(Serialize, Debug)]
pub struct ConfigItem {
    pub key: &'static str,
    pub label: &'static str,
    pub env: &'static str,
    pub secret: bool,
    pub required: bool,
    /// hodnota je k dispozici (z webu, env nebo výchozí)
    pub set: bool,
    /// hodnota uložená z webu; u tajných vždy prázdná, tajné hodnoty API nikdy nevrací
    pub value: String,
    /// platná hodnota bez uložené (env / výchozí); u tajných prázdná
    pub fallback: String,
}

#[derive(Serialize, Debug)]
pub struct ModuleItem {
    pub id: &'static str,
    pub name: &'static str,
    pub version: u32,
    pub description: &'static str,
    /// enabled | disabled | error
    pub state: &'static str,
    pub error: Option<String>,
    pub capabilities: Vec<String>,
    pub config: Vec<ConfigItem>,
}

#[derive(Serialize)]
pub struct Modules {
    pub modules: Vec<ModuleItem>,
    pub trust: Vec<String>,
    pub can_manage: bool,
}

pub fn modules_data(rt: &Runtime) -> Modules {
    let modules = rt
        .modules()
        .iter()
        .map(|m| {
            let mf = m.manifest();
            let (state, error) = match rt.state(mf.id) {
                ModuleState::Enabled => ("enabled", None),
                ModuleState::Disabled => ("disabled", None),
                ModuleState::Error(e) => ("error", Some(e)),
            };
            let cfg = rt.config(mf.id);
            let stored = rt.stored_config(mf.id);
            let config = mf
                .config
                .iter()
                .map(|f| ConfigItem {
                    key: f.key,
                    label: f.label,
                    env: f.env,
                    secret: f.secret,
                    required: f.required,
                    set: cfg.is_set(f.key),
                    value: if f.secret { String::new() } else { stored.get(f.key).cloned().unwrap_or_default() },
                    fallback: if f.secret { String::new() } else { cfg.get(f.key).unwrap_or("").to_string() },
                })
                .collect();
            ModuleItem {
                id: mf.id,
                name: mf.name,
                version: mf.version,
                description: mf.description,
                state,
                error,
                capabilities: mf.capabilities.iter().map(|c| c.to_string()).collect(),
                config,
            }
        })
        .collect();
    Modules { modules, trust: rt.trust(), can_manage: may("modules:manage") }
}

async fn modules(State(rt): State<Arc<Runtime>>) -> Json<Modules> {
    Json(modules_data(&rt))
}

fn known(rt: &Runtime, id: &str) -> bool {
    rt.modules().iter().any(|m| m.manifest().id == id)
}

async fn set_enabled(rt: &Runtime, id: &str, on: bool) -> Response {
    if !known(rt, id) {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "modul neexistuje" }))).into_response();
    }
    match rt.set_enabled(id, on) {
        Ok(_) => {
            audit(if on { "modul-zapnut" } else { "modul-vypnut" }, id);
            Json(modules_data(rt)).into_response()
        }
        Err(e) => bad(format!("{e:#}")),
    }
}

async fn enable(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    set_enabled(&rt, &id, true).await
}

async fn disable(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    set_enabled(&rt, &id, false).await
}

/// Netajná nastavení modulu: `{"klíč": "hodnota"}`; prázdná hodnota = použít env / výchozí.
async fn save_config(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>, Json(v): Json<Value>) -> Response {
    if !known(&rt, &id) {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "modul neexistuje" }))).into_response();
    }
    let Some(obj) = v.as_object() else { return bad("tělo musí být objekt {klíč: hodnota}".into()) };
    let values: BTreeMap<String, String> = obj
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() })))
        .collect();
    match rt.set_config(&id, &values) {
        Ok(_) => {
            // jen názvy polí, ne hodnoty
            audit("modul-nastaveni", &format!("{id}: {}", values.keys().cloned().collect::<Vec<_>>().join(", ")));
            Json(modules_data(&rt)).into_response()
        }
        Err(e) => bad(format!("{e:#}")),
    }
}

/// Pořadí důvěry zdrojů: `{"trust": ["garmin-bridge", "manual"]}`.
async fn save_trust(State(rt): State<Arc<Runtime>>, Json(v): Json<Value>) -> Response {
    let Some(list) = v.get("trust").and_then(Value::as_array) else { return bad("chybí seznam trust".into()) };
    let order: Vec<String> = list.iter().filter_map(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    let joined = order.join(", ");
    match rt.set_trust(order) {
        Ok(()) => {
            audit("duvera-zdroju", &joined);
            Json(modules_data(&rt)).into_response()
        }
        Err(e) => bad(format!("{e:#}")),
    }
}

#[derive(Serialize, Debug)]
pub struct JobItem {
    pub module: &'static str,
    pub module_name: &'static str,
    pub job: &'static str,
    pub label: &'static str,
    pub interval_min: u64,
    pub last_start: Option<String>,
    pub running: bool,
}

#[derive(Serialize, Debug)]
pub struct RunItem {
    pub started_at: String,
    pub module: String,
    pub job: String,
    pub result: String,
    pub records: Option<f64>,
    pub message: String,
}

#[derive(Serialize)]
pub struct Jobs {
    pub jobs: Vec<JobItem>,
    pub runs: Vec<RunItem>,
    pub can_run: bool,
}

pub fn jobs_data(rt: &Runtime) -> anyhow::Result<Jobs> {
    let fmt = "%Y-%m-%d %H:%M:%S";
    let mut list = vec![];
    for m in rt.enabled() {
        let mf = m.manifest();
        for j in m.jobs() {
            list.push(JobItem {
                module: mf.id,
                module_name: mf.name,
                job: j.id,
                label: j.label,
                interval_min: j.interval.as_secs() / 60,
                last_start: rt.scheduler().last_start(mf.id, j.id).map(|t| t.format(fmt).to_string()),
                running: rt.scheduler().is_running(mf.id, j.id),
            });
        }
    }
    let mut runs = vec![];
    if let Some(df) = jobs::recent_runs(rt, 50)? {
        let (st, m, j, r, msg) = (col_str(&df, "started_at"), col_str(&df, "module"), col_str(&df, "job"), col_str(&df, "result"), col_str(&df, "message"));
        let rec = col_f64(&df, "records");
        for i in 0..df.height() {
            runs.push(RunItem {
                started_at: st[i].clone(),
                module: m[i].clone(),
                job: j[i].clone(),
                result: r[i].clone(),
                records: rec[i],
                message: msg[i].clone(),
            });
        }
    }
    Ok(Jobs { jobs: list, runs, can_run: may("jobs:run") })
}

async fn jobs_list(State(rt): State<Arc<Runtime>>) -> Response {
    match jobs_data(&rt) {
        Ok(j) => Json(j).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

/// Spustí job na pozadí (202); výsledek je pak v seznamu běhů.
async fn run_job(State(rt): State<Arc<Runtime>>, UrlPath((module, job)): UrlPath<(String, String)>) -> Response {
    let exists = rt.is_enabled(&module) && rt.jobs_of(&module).iter().any(|j| j.id == job);
    if !exists || rt.scheduler().is_running(&module, &job) {
        return (StatusCode::CONFLICT, Json(json!({ "error": "job neběží: modul je vypnutý, job neexistuje nebo už běží" }))).into_response();
    }
    audit("job-spusten", &format!("{module}/{job}"));
    tokio::spawn(async move {
        jobs::run_job(&rt, &module, &job).await;
    });
    StatusCode::ACCEPTED.into_response()
}

// ---------- oprávnění pro API tokeny (#116) ----------

/// Oprávnění jádra s popisem (skupina, oprávnění, popis).
const CORE_PERMISSIONS: &[(&str, &str, &str)] = &[
    ("Data", "activities:read", "číst aktivity a přehled"),
    ("Data", "activities:write", "zapisovat a mazat ruční aktivity"),
    ("Data", "health:read", "číst denní zdraví (spánek, HRV, klidový tep)"),
    ("Data", "plan:read", "číst plán, kalendář, závody a zóny"),
    ("Data", "plan:write", "měnit plán, závody a zóny"),
    ("Data", "comments:write", "psát komentáře"),
    ("Data", "data:write", "zapisovat data"),
    ("Data", "data:delete", "mazat data"),
    ("Správa", "jobs:read", "číst joby a jejich běhy"),
    ("Správa", "jobs:run", "spouštět joby (synchronizace)"),
    ("Správa", "modules:read", "číst moduly"),
    ("Správa", "modules:manage", "zapínat a nastavovat moduly"),
    ("Správa", "users:manage", "spravovat uživatele a audit"),
    ("Správa", "tokens:manage", "spravovat API tokeny"),
];

#[derive(Serialize, Debug, PartialEq)]
pub struct Permission {
    pub group: String,
    pub perm: String,
    pub label: String,
    /// Smí ho přihlášený uživatel dát tokenu (token nesmí víc než jeho role)?
    pub allowed: bool,
}

/// Všechna oprávnění, která runlab zná: jádro, moduly (z manifestů) a zápis do tabulek (`ingest:<tabulka>`).
pub fn permission_list(rt: &Runtime) -> Vec<Permission> {
    let p = |group: &str, perm: &str, label: String| Permission { group: group.into(), perm: perm.into(), allowed: may(perm), label };
    let mut out: Vec<Permission> = CORE_PERMISSIONS.iter().map(|(g, perm, l)| p(g, perm, l.to_string())).collect();
    for m in rt.modules() {
        let man = m.manifest();
        for perm in man.permissions {
            let what = match perm.rsplit(':').next() {
                Some("read") => "číst",
                Some("write") => "zapisovat",
                Some("sync") => "synchronizovat",
                _ => "použít",
            };
            out.push(p(&format!("Modul {}", man.name), perm, format!("{what} ({})", man.name)));
        }
    }
    for t in crate::schema::TABLES.iter().filter(|t| t.name != "job_runs") {
        out.push(p("Zápis do tabulek (ingest)", &format!("ingest:{}", t.name), format!("POST /api/ingest/{}", t.name)));
    }
    out
}

async fn permissions(State(rt): State<Arc<Runtime>>) -> Response {
    Json(json!({ "permissions": permission_list(&rt) })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    #[test]
    fn seznam_opravneni() {
        let dir = std::env::temp_dir().join(format!("runlab-perms-{}", std::process::id()));
        let rt = Runtime::new(Store::open(&dir).unwrap(), vec![]).unwrap();
        let l = permission_list(&rt);
        let _ = std::fs::remove_dir_all(&dir);
        let has = |p: &str| l.iter().any(|x| x.perm == p);
        assert!(has("plan:write") && has("jobs:run") && has("ingest:plan_entries"));
        assert!(!has("ingest:job_runs"), "job_runs přes ingest nejde");
        assert!(l.iter().all(|x| x.allowed), "bez přihlášení (testy) se nic neomezuje");
        assert_eq!(l.iter().filter(|x| x.perm == "plan:read").count(), 1);
    }
}
