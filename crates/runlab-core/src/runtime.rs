//! Běhové prostředí jádra: úložiště, nastavení a registr modulů (zapnutí/vypnutí za běhu).
use crate::{
    audit::audit,
    auth,
    jobs::{self, Event, JobSpec, RunResult, Scheduler},
    module::{Module, ModuleConfig, Widget},
    settings::{ModuleSettings, Settings},
    store::Store,
    web,
};
use anyhow::{anyhow, bail, Result};
use axum::{
    extract::{Path as UrlPath, Request, State},
    http::{Method, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Form, Router,
};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, RwLock},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModuleState {
    Disabled,
    Enabled,
    /// Zapnutý v nastavení, ale kontrola selhala; chová se jako vypnutý.
    Error(String),
}

type EnvFn = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

pub struct Runtime {
    pub store: Store,
    modules: Vec<Arc<dyn Module>>,
    settings: RwLock<Settings>,
    state: RwLock<HashMap<&'static str, ModuleState>>,
    settings_path: PathBuf,
    env: EnvFn,
    scheduler: Scheduler,
    events: tokio::sync::broadcast::Sender<Event>,
}

/// Položka menu: (popisek, cesta).
pub type Nav = Vec<(String, String)>;

impl Runtime {
    /// Načte nastavení a zapne moduly, které mají být zapnuté.
    pub fn new(store: Store, modules: Vec<Arc<dyn Module>>) -> Result<Arc<Self>> {
        Self::with_env(store, modules, Box::new(|k| std::env::var(k).ok()))
    }

    pub fn with_env(store: Store, modules: Vec<Arc<dyn Module>>, env: EnvFn) -> Result<Arc<Self>> {
        let mut ids = std::collections::HashSet::new();
        for m in &modules {
            let id = m.manifest().id;
            if !ids.insert(id) || id == crate::schema::SOURCE_MANUAL {
                bail!("neplatné nebo duplicitní id modulu: {id}");
            }
        }
        let settings_path = store.dir().join("settings.json");
        let mut settings = Settings::load(&settings_path)?;
        for m in &modules {
            let mf = m.manifest();
            settings
                .modules
                .entry(mf.id.to_string())
                .or_insert_with(|| ModuleSettings { enabled: mf.default_enabled, ..Default::default() });
        }
        let rt = Arc::new(Runtime {
            store,
            modules,
            settings: RwLock::new(settings),
            state: RwLock::new(HashMap::new()),
            settings_path,
            env,
            scheduler: Scheduler::default(),
            events: tokio::sync::broadcast::channel(256).0,
        });
        for m in &rt.modules {
            rt.refresh(m.manifest().id);
        }
        rt.save()?;
        Ok(rt)
    }

    fn save(&self) -> Result<()> {
        self.settings.read().unwrap().save(&self.settings_path)
    }

    fn module(&self, id: &str) -> Result<&Arc<dyn Module>> {
        self.modules.iter().find(|m| m.manifest().id == id).ok_or_else(|| anyhow!("neznámý modul {id}"))
    }

    /// Přepočítá stav modulu podle nastavení a kontroly konfigurace.
    fn refresh(&self, id: &str) -> ModuleState {
        let Ok(m) = self.module(id) else { return ModuleState::Disabled };
        let enabled = self.settings.read().unwrap().modules.get(id).is_some_and(|s| s.enabled);
        let st = if !enabled {
            ModuleState::Disabled
        } else {
            match m.check(&self.config(id)) {
                Ok(()) => ModuleState::Enabled,
                Err(e) => ModuleState::Error(format!("{e:#}")),
            }
        };
        self.state.write().unwrap().insert(m.manifest().id, st.clone());
        st
    }

    pub fn modules(&self) -> &[Arc<dyn Module>] {
        &self.modules
    }

    pub fn state(&self, id: &str) -> ModuleState {
        self.state.read().unwrap().get(id).cloned().unwrap_or(ModuleState::Disabled)
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        self.state(id) == ModuleState::Enabled
    }

    /// Zapnuté moduly (pro jádro: kdo dodává data, kdo má widgety…).
    pub fn enabled(&self) -> Vec<Arc<dyn Module>> {
        self.modules.iter().filter(|m| self.is_enabled(m.manifest().id)).cloned().collect()
    }

    pub fn scheduler(&self) -> &Scheduler {
        &self.scheduler
    }

    pub fn jobs_of(&self, id: &str) -> Vec<JobSpec> {
        self.module(id).map(|m| m.jobs()).unwrap_or_default()
    }

    /// Pošle událost zapnutým modulům (doručuje smyčka z `jobs::start`).
    pub fn publish(&self, event: Event) {
        let _ = self.events.send(event);
    }

    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    pub fn config(&self, id: &str) -> ModuleConfig {
        let Ok(m) = self.module(id) else { return ModuleConfig::default() };
        let s = self.settings.read().unwrap();
        ModuleConfig::resolve(m.manifest(), s.modules.get(id).map(|x| &x.config), &*self.env)
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<ModuleState> {
        self.module(id)?;
        self.settings.write().unwrap().modules.entry(id.to_string()).or_default().enabled = enabled;
        self.save()?;
        Ok(self.refresh(id))
    }

    /// Uloží netajné položky konfigurace. Tajné nebo neznámé položky odmítne.
    pub fn set_config(&self, id: &str, values: &BTreeMap<String, String>) -> Result<ModuleState> {
        let mf = self.module(id)?.manifest();
        for k in values.keys() {
            match mf.config.iter().find(|f| f.key == k) {
                None => bail!("modul {id} nemá nastavení {k}"),
                Some(f) if f.secret => bail!("{k} je tajná hodnota, nastavuje se jen v .env"),
                _ => {}
            }
        }
        {
            let mut s = self.settings.write().unwrap();
            let cfg = &mut s.modules.entry(id.to_string()).or_default().config;
            for (k, v) in values {
                if v.trim().is_empty() {
                    cfg.remove(k);
                } else {
                    cfg.insert(k.clone(), v.trim().to_string());
                }
            }
        }
        self.save()?;
        Ok(self.refresh(id))
    }

    /// Pořadí důvěry zdrojů: z nastavení, jinak zapnuté zdroje v pořadí registrace a `manual`.
    /// Netajná nastavení modulu uložená z webu (bez env a výchozích hodnot).
    pub fn stored_config(&self, id: &str) -> BTreeMap<String, String> {
        self.settings.read().unwrap().modules.get(id).map(|s| s.config.clone()).unwrap_or_default()
    }

    pub fn trust(&self) -> Vec<String> {
        let s = self.settings.read().unwrap();
        if !s.trust.is_empty() {
            return s.trust.clone();
        }
        let mut t: Vec<String> = self.modules.iter().map(|m| m.manifest().id.to_string()).collect();
        t.push(crate::schema::SOURCE_MANUAL.into());
        t
    }

    pub fn set_trust(&self, order: Vec<String>) -> Result<()> {
        self.settings.write().unwrap().trust = order;
        self.save()
    }

    pub fn nav(&self) -> Nav {
        let mut nav: Nav = vec![
            ("Přehled".into(), "/".into()),
            ("Aktivity".into(), "/activities".into()),
            ("Kalendář".into(), "/kalendar".into()),
            ("Plán".into(), "/plan".into()),
            ("Závody".into(), "/zavody".into()),
        ];
        for m in self.enabled() {
            let mf = m.manifest();
            for e in mf.nav {
                // axum připojí routu "/" modulu jako "/m/<id>" (bez lomítka na konci)
                let path = if e.path == "/" { "" } else { e.path };
                nav.push((e.label.into(), format!("/m/{}{path}", mf.id)));
            }
        }
        nav.push(("Joby".into(), "/joby".into()));
        nav.push(("Moduly".into(), "/moduly".into()));
        // odkazy, na které uživatel nemá oprávnění, se nezobrazí (vynucuje to auth::protect)
        nav.retain(|(_, path)| auth::required_permission(&Method::GET, path).is_none_or(|p| auth::may(&p)));
        nav
    }

    pub fn page(&self, title: &str, body: String) -> Html<String> {
        web::page(&self.nav(), title, body)
    }

    pub fn widgets(&self) -> Vec<Widget> {
        self.enabled()
            .iter()
            .flat_map(|m| m.widgets(self))
            .filter(|w| w.permission.is_none_or(auth::may))
            .collect()
    }

    /// Karty modulů pro přehled webové aplikace, jen ty, na které má uživatel oprávnění.
    pub fn cards(&self) -> Vec<crate::module::Card> {
        self.enabled()
            .iter()
            .flat_map(|m| {
                let id = m.manifest().id;
                m.cards(self).into_iter().map(move |c| crate::module::Card { module: id, ..c })
            })
            .filter(|c| c.permission.is_none_or(auth::may))
            .collect()
    }

    /// Data zapnutých modulů k aktivitě pro webovou aplikaci (id modulu → JSON), podle oprávnění `<id>:read`.
    pub fn activity_data(&self, activity_id: &str) -> serde_json::Map<String, serde_json::Value> {
        self.enabled()
            .iter()
            .filter(|m| auth::may(&format!("{}:read", m.manifest().id)))
            .filter_map(|m| Some((m.manifest().id.to_string(), m.activity_data(self, activity_id)?)))
            .collect()
    }

    pub fn activity_panels(&self, activity_id: &str) -> Vec<Widget> {
        self.enabled()
            .iter()
            .flat_map(|m| m.activity_panels(self, activity_id))
            .filter(|w| w.permission.is_none_or(auth::may))
            .collect()
    }

    /// Routy jádra pro správu modulů a routy všech modulů pod `/m/<id>`.
    /// Routy vypnutého modulu vrací 404, takže zapnutí a vypnutí funguje bez restartu.
    pub fn router(self: &Arc<Self>) -> Router {
        let mut r = Router::new()
            .route("/moduly", get(modules_page).post(save_trust))
            .route("/moduly/{id}/zapnout", post(enable))
            .route("/moduly/{id}/vypnout", post(disable))
            .route("/moduly/{id}/nastaveni", post(save_config))
            .route("/sync", post(sync_all))
            .route("/joby", get(jobs_page))
            .route("/joby/{module}/{job}/spustit", post(run_job_now))
            .with_state(self.clone())
            .merge(crate::manual::router(self.clone()))
            .merge(crate::calendar::router(self.clone()))
            .merge(crate::detail::router(self.clone()))
            .merge(crate::ingest::router(self.clone()));
        for m in &self.modules {
            if let Some(mr) = m.router(self.clone()) {
                let id = m.manifest().id;
                let guard = middleware::from_fn_with_state((self.clone(), id), only_enabled);
                r = r.nest(&format!("/m/{id}"), mr.layer(guard));
            }
        }
        r
    }
}

async fn only_enabled(State((rt, id)): State<(Arc<Runtime>, &'static str)>, req: Request, next: Next) -> Response {
    if rt.is_enabled(id) {
        next.run(req).await
    } else {
        (StatusCode::NOT_FOUND, "modul je vypnutý").into_response()
    }
}

fn bad(e: anyhow::Error) -> Response {
    (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response()
}

async fn enable(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    match rt.set_enabled(&id, true) {
        Ok(_) => {
            audit("modul-zapnut", &id);
            Redirect::to("/moduly").into_response()
        }
        Err(e) => bad(e),
    }
}

async fn disable(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    match rt.set_enabled(&id, false) {
        Ok(_) => {
            audit("modul-vypnut", &id);
            Redirect::to("/moduly").into_response()
        }
        Err(e) => bad(e),
    }
}

async fn save_config(
    State(rt): State<Arc<Runtime>>,
    UrlPath(id): UrlPath<String>,
    Form(values): Form<BTreeMap<String, String>>,
) -> Response {
    match rt.set_config(&id, &values) {
        Ok(_) => {
            // jen názvy polí, ne hodnoty
            audit("modul-nastaveni", &format!("{id}: {}", values.keys().cloned().collect::<Vec<_>>().join(", ")));
            Redirect::to("/moduly").into_response()
        }
        Err(e) => bad(e),
    }
}

async fn save_trust(State(rt): State<Arc<Runtime>>, Form(f): Form<BTreeMap<String, String>>) -> Response {
    let order = f
        .get("trust")
        .map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())
        .unwrap_or_default();
    match rt.set_trust(order) {
        Ok(()) => {
            audit("duvera-zdroju", f.get("trust").map(String::as_str).unwrap_or(""));
            Redirect::to("/moduly").into_response()
        }
        Err(e) => bad(e),
    }
}

/// Tlačítko Synchronizovat: hned spustí všechny joby zapnutých modulů.
async fn sync_all(State(rt): State<Arc<Runtime>>) -> Response {
    audit("synchronizace", "");
    let results = jobs::run_all(&rt).await;
    let mut b = String::from("<h2>Synchronizace</h2>");
    if results.is_empty() {
        b += "<p class=\"mut\">Žádný zapnutý modul nemá joby.</p>";
    } else {
        b += "<table><tr><th class=\"l\">Modul</th><th class=\"l\">Job</th><th class=\"l\">Výsledek</th></tr>";
        for (m, j, r) in &results {
            let r = match r {
                RunResult::Ok(o) => format!("ok: {}", o.message),
                RunResult::Failed(e) => format!("chyba: {e}"),
                RunResult::Skipped => "přeskočeno (už běží)".into(),
            };
            b += &format!("<tr><td class=\"l\">{}</td><td class=\"l\">{}</td><td class=\"l\">{}</td></tr>", web::esc(m), web::esc(j), web::esc(&r));
        }
        b += "</table>";
    }
    let failed = results.iter().any(|(_, _, r)| matches!(r, RunResult::Failed(_)));
    let status = if failed { StatusCode::BAD_GATEWAY } else { StatusCode::OK };
    (status, rt.page("Synchronizace", b + "<p><a href=\"/joby\">Joby a historie běhů</a></p>")).into_response()
}

async fn run_job_now(State(rt): State<Arc<Runtime>>, UrlPath((module, job)): UrlPath<(String, String)>) -> Response {
    audit("job-spusten", &format!("{module}/{job}"));
    match jobs::run_job(&rt, &module, &job).await {
        RunResult::Skipped => (StatusCode::CONFLICT, "job neběží: modul je vypnutý, job neexistuje nebo už běží").into_response(),
        _ => Redirect::to("/joby").into_response(),
    }
}

async fn jobs_page(State(rt): State<Arc<Runtime>>) -> Html<String> {
    use web::{col_f64, col_str, esc};
    let fmt = "%Y-%m-%d %H:%M:%S";
    let mut rows = String::new();
    for m in rt.enabled() {
        let id = m.manifest().id;
        for j in m.jobs() {
            let last = rt.scheduler.last_start(id, j.id).map(|t| t.format(fmt).to_string()).unwrap_or("–".into());
            let action = if rt.scheduler.is_running(id, j.id) {
                "běží…".to_string()
            } else {
                format!("<form method=\"post\" action=\"/joby/{}/{}/spustit\"><button>Spustit</button></form>", esc(id), esc(j.id))
            };
            rows += &format!(
                "<tr><td class=\"l\">{}</td><td class=\"l\">{}</td><td>{} min</td><td>{last}</td><td>{action}</td></tr>",
                esc(m.manifest().name),
                esc(j.label),
                j.interval.as_secs() / 60,
            );
        }
    }
    let mut b = String::from("<h2>Joby</h2>");
    if rows.is_empty() {
        b += "<p class=\"mut\">Žádný zapnutý modul nemá joby.</p>";
    } else {
        b += "<table><tr><th class=\"l\">Modul</th><th class=\"l\">Job</th><th>Interval</th><th>Poslední start</th><th></th></tr>";
        b += &rows;
        b += "</table>";
    }
    b += "<h2>Poslední běhy</h2>";
    match jobs::recent_runs(&rt, 50) {
        Ok(Some(df)) => {
            let cols: Vec<Vec<String>> = ["started_at", "module", "job", "result"].iter().map(|c| col_str(&df, c)).collect();
            let (rec, msg) = (col_f64(&df, "records"), col_str(&df, "message"));
            b += "<table><tr><th class=\"l\">Start</th><th class=\"l\">Modul</th><th class=\"l\">Job</th><th class=\"l\">Výsledek</th><th>Záznamů</th><th class=\"l\">Zpráva</th></tr>";
            for i in 0..df.height() {
                b += "<tr>";
                for c in &cols {
                    b += &format!("<td class=\"l\">{}</td>", esc(&c[i]));
                }
                b += &format!("<td>{}</td><td class=\"l\">{}</td></tr>", rec[i].map(|x| x.to_string()).unwrap_or_default(), esc(&msg[i]));
            }
            b += "</table>";
        }
        Ok(None) => b += "<p class=\"mut\">Zatím žádné běhy.</p>",
        Err(e) => b += &format!("<p>Historii nejde načíst: {}</p>", esc(&format!("{e:#}"))),
    }
    rt.page("Joby", b)
}

async fn modules_page(State(rt): State<Arc<Runtime>>) -> Html<String> {
    use web::esc;
    let mut b = String::from("<h2>Moduly</h2>");
    if rt.modules.is_empty() {
        b += "<p class=\"mut\">Žádné moduly nejsou nainstalované. Jádro funguje i bez nich.</p>";
    }
    for m in &rt.modules {
        let mf = m.manifest();
        let (state, action, label) = match rt.state(mf.id) {
            ModuleState::Enabled => ("<b>zapnutý</b>".to_string(), "vypnout", "Vypnout"),
            ModuleState::Disabled => ("vypnutý".to_string(), "zapnout", "Zapnout"),
            ModuleState::Error(e) => (format!("<b>chyba:</b> {}", esc(&e)), "vypnout", "Vypnout"),
        };
        let caps: Vec<String> = mf.capabilities.iter().map(|c| c.to_string()).collect();
        b += &format!(
            "<h3>{} <span class=\"mut\">{} v{}</span></h3><p>{}</p><p>Stav: {} · schopnosti: {}</p>\
             <form method=\"post\" action=\"/moduly/{}/{}\"><button>{}</button></form>",
            esc(mf.name),
            esc(mf.id),
            mf.version,
            esc(mf.description),
            state,
            esc(&caps.join(", ")),
            esc(mf.id),
            action,
            label
        );
        if !mf.config.is_empty() {
            let cfg = rt.config(mf.id);
            let stored = rt.settings.read().unwrap().modules.get(mf.id).map(|s| s.config.clone()).unwrap_or_default();
            b += &format!("<form method=\"post\" action=\"/moduly/{}/nastaveni\"><table>", esc(mf.id));
            let mut editable = false;
            for f in mf.config {
                let value = if f.secret {
                    format!(
                        "{} <span class=\"mut\">(tajné, jen v .env jako {})</span>",
                        if cfg.is_set(f.key) { "nastaveno" } else { "<b>chybí</b>" },
                        esc(f.env)
                    )
                } else {
                    editable = true;
                    format!(
                        "<input name=\"{}\" value=\"{}\" placeholder=\"{}\"> <span class=\"mut\">env {}</span>",
                        esc(f.key),
                        esc(stored.get(f.key).map(String::as_str).unwrap_or("")),
                        esc(cfg.get(f.key).unwrap_or("")),
                        esc(f.env)
                    )
                };
                b += &format!("<tr><td class=\"l\">{}{}</td><td class=\"l\">{}</td></tr>", esc(f.label), if f.required { " *" } else { "" }, value);
            }
            b += "</table>";
            if editable {
                b += "<button>Uložit nastavení</button>";
            }
            b += "</form>";
        }
    }
    b += &format!(
        "<h2>Pořadí důvěry zdrojů</h2><p class=\"mut\">Když stejný běh nebo den přijde z více zdrojů, \
         použije se ten dřív v seznamu. Odděl čárkou.</p><form method=\"post\" action=\"/moduly\">\
         <input name=\"trust\" size=\"60\" value=\"{}\"> <button>Uložit</button></form>",
        esc(&rt.trust().join(", "))
    );
    rt.page("Moduly", b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        module::{Capability, ConfigField, Manifest, NavEntry},
        store::tests::TempDir,
    };
    use axum::body::Body;
    use tower::ServiceExt;

    static TEST: Manifest = Manifest {
        id: "test",
        name: "Testovací modul",
        description: "jen pro testy",
        version: 1,
        capabilities: &[Capability::View],
        config: &[
            ConfigField { key: "url", label: "Adresa", env: "TEST_URL", secret: false, required: true, default: None },
            ConfigField { key: "key", label: "Klíč", env: "TEST_KEY", secret: true, required: true, default: None },
        ],
        permissions: &["test:read"],
        nav: &[NavEntry { label: "Test", path: "/" }],
        default_enabled: false,
    };

    struct TestModule;
    impl Module for TestModule {
        fn manifest(&self) -> &'static Manifest {
            &TEST
        }
        fn router(&self, _rt: Arc<Runtime>) -> Option<Router> {
            Some(Router::new().route("/", get(|| async { "ahoj z modulu" })))
        }
    }

    fn runtime(dir: &TempDir, key: Option<&'static str>) -> Arc<Runtime> {
        let store = Store::open(&dir.0).unwrap();
        Runtime::with_env(
            store,
            vec![Arc::new(TestModule)],
            Box::new(move |k| (k == "TEST_KEY").then(|| key.map(String::from)).flatten()),
        )
        .unwrap()
    }

    async fn status(rt: &Arc<Runtime>, method: &str, uri: &str) -> StatusCode {
        let req = axum::http::Request::builder().method(method).uri(uri).body(Body::empty()).unwrap();
        rt.router().oneshot(req).await.unwrap().status()
    }

    #[tokio::test]
    async fn jadro_bez_modulu_funguje() {
        let dir = TempDir::new("rt-empty");
        let rt = Runtime::new(Store::open(&dir.0).unwrap(), vec![]).unwrap();
        assert_eq!(status(&rt, "GET", "/moduly").await, StatusCode::OK);
        assert_eq!(status(&rt, "GET", "/joby").await, StatusCode::OK);
        assert_eq!(status(&rt, "POST", "/sync").await, StatusCode::OK);
        assert_eq!(status(&rt, "POST", "/joby/test/sync/spustit").await, StatusCode::CONFLICT);
        assert_eq!(rt.trust(), vec!["manual".to_string()]);
    }

    #[tokio::test]
    async fn zapnuti_vypnuti_za_behu_a_routy() {
        let dir = TempDir::new("rt-toggle");
        let rt = runtime(&dir, Some("tajne"));
        assert_eq!(rt.state("test"), ModuleState::Disabled);
        assert_eq!(status(&rt, "GET", "/m/test").await, StatusCode::NOT_FOUND);

        // bez povinné adresy skončí zapnutí chybou a modul se chová jako vypnutý
        assert!(matches!(rt.set_enabled("test", true).unwrap(), ModuleState::Error(_)));
        assert_eq!(status(&rt, "GET", "/m/test").await, StatusCode::NOT_FOUND);

        let cfg = BTreeMap::from([("url".to_string(), "http://x".to_string())]);
        assert_eq!(rt.set_config("test", &cfg).unwrap(), ModuleState::Enabled);
        assert_eq!(status(&rt, "GET", "/m/test").await, StatusCode::OK);
        assert!(rt.nav().iter().any(|(l, p)| l == "Test" && p == "/m/test"));

        assert_eq!(status(&rt, "POST", "/moduly/test/vypnout").await, StatusCode::SEE_OTHER);
        assert_eq!(status(&rt, "GET", "/m/test").await, StatusCode::NOT_FOUND);
        assert!(!rt.nav().iter().any(|(l, _)| l == "Test"));
    }

    #[test]
    fn api_modulu_nevraci_tajne_hodnoty() {
        let dir = TempDir::new("rt-admin-api");
        let rt = runtime(&dir, Some("tajne-heslo"));
        rt.set_config("test", &BTreeMap::from([("url".into(), "http://x".into())])).unwrap();
        rt.set_enabled("test", true).unwrap();
        let d = crate::admin_api::modules_data(&rt);
        let m = &d.modules[0];
        assert_eq!((m.id, m.state), ("test", "enabled"));
        let key = m.config.iter().find(|c| c.key == "key").unwrap();
        assert!(key.secret && key.set && key.value.is_empty() && key.fallback.is_empty());
        let url = m.config.iter().find(|c| c.key == "url").unwrap();
        assert_eq!((url.value.as_str(), url.set), ("http://x", true));
        let json = serde_json::to_string(&serde_json::json!({ "m": format!("{:?}", d.modules) })).unwrap();
        assert!(!json.contains("tajne-heslo"), "tajná hodnota nesmí do API");
    }

    #[test]
    fn nastaveni_preziji_restart_a_tajne_hodnoty_se_neukladaji() {
        let dir = TempDir::new("rt-persist");
        let rt = runtime(&dir, Some("tajne"));
        rt.set_config("test", &BTreeMap::from([("url".into(), "http://x".into())])).unwrap();
        rt.set_enabled("test", true).unwrap();
        let secret = BTreeMap::from([("key".to_string(), "uniklo".to_string())]);
        assert!(rt.set_config("test", &secret).is_err());
        drop(rt);

        let raw = std::fs::read_to_string(dir.0.join("settings.json")).unwrap();
        assert!(!raw.contains("tajne") && !raw.contains("uniklo"));
        let rt = runtime(&dir, Some("tajne"));
        assert_eq!(rt.state("test"), ModuleState::Enabled);
        assert_eq!(rt.config("test").get("key"), Some("tajne"));

        // bez tajné hodnoty v env je modul po startu v chybě
        drop(rt);
        let rt = runtime(&dir, None);
        assert!(matches!(rt.state("test"), ModuleState::Error(_)));
    }
}
