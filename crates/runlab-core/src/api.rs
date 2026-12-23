//! JSON API pro webovou aplikaci (`web/`) a servírování jejího sestaveného buildu pod `/app`.
//!
//! API je za stejným přihlášením jako zbytek aplikace ([`crate::auth::protect`]): relace z cookie,
//! zápisy s hlavičkou `X-CSRF-Token` (hodnotu vrací `GET /api/v1/me`).

use crate::{auth, runtime::Runtime};
use axum::{
    body::Body,
    extract::{Path as UrlPath, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Json, Response},
    routing::get,
    Router,
};
use serde::Serialize;
use std::{
    path::{Component, Path, PathBuf},
    sync::Arc,
};

/// Položka menu webové aplikace. `legacy` = stránka zatím existuje jen ve staré HTML verzi.
#[derive(Serialize, Debug, PartialEq)]
pub struct NavItem {
    pub label: String,
    pub href: String,
    pub group: &'static str,
    pub legacy: bool,
}

#[derive(Serialize)]
struct Me {
    name: String,
    role: String,
    csrf: String,
    can: Can,
}

#[derive(Serialize)]
struct Can {
    sync: bool,
    users: bool,
    tokens: bool,
}

/// Cesty menu (jádro a moduly) → stránky webové aplikace; stejné staré adresy přesměrují.
const PORTED: &[(&str, &str)] = &[
    ("/", "/app/"),
    ("/activities", "/app/aktivity"),
    ("/kalendar", "/app/kalendar"),
    ("/zavody", "/app/zavody"),
    ("/zony", "/app/zony"),
    ("/moduly", "/app/moduly"),
    ("/joby", "/app/joby"),
    ("/ucet", "/app/ucet"),
    ("/uzivatele", "/app/uzivatele"),
    ("/tokeny", "/app/tokeny"),
    ("/audit", "/app/audit"),
    ("/m/readiness", "/app/m/readiness"),
    ("/m/progress", "/app/m/progress"),
    ("/m/race-prep", "/app/m/race-prep"),
    ("/m/costs", "/app/m/costs"),
    ("/m/sheet", "/app/m/sheet"),
    ("/m/body", "/app/m/body"),
];

/// Menu podle zapnutých modulů a oprávnění, rozdělené do skupin Trénink, Analýza a Správa.
pub fn nav(rt: &Runtime) -> Vec<NavItem> {
    let core = ["/", "/activities", "/kalendar", "/plan", "/zavody", "/zony"];
    let admin = ["/joby", "/moduly"];
    let mut items: Vec<NavItem> = rt
        .nav()
        .into_iter()
        .map(|(label, path)| {
            let group = if core.contains(&path.as_str()) {
                "trenink"
            } else if admin.contains(&path.as_str()) {
                "sprava"
            } else {
                "analyza"
            };
            let ported = PORTED.iter().find(|(old, _)| *old == path);
            NavItem { label, href: ported.map_or(path.clone(), |(_, new)| new.to_string()), group, legacy: ported.is_none() }
        })
        .collect();
    if let Some(u) = auth::current() {
        let mut extra = |label: &str, href: &str| {
            let ported = PORTED.iter().find(|(old, _)| *old == href);
            items.push(NavItem {
                label: label.into(),
                href: ported.map_or(href.to_string(), |(_, new)| new.to_string()),
                group: "sprava",
                legacy: ported.is_none(),
            });
        };
        if u.allows("users:manage") {
            extra("Uživatelé", "/uzivatele");
            extra("Audit", "/audit");
        }
        if u.allows("tokens:manage") {
            extra("Tokeny", "/tokeny");
        }
        extra("Účet", "/ucet");
    }
    items
}

async fn me() -> Response {
    let Some(u) = auth::current() else {
        return (StatusCode::UNAUTHORIZED, "nepřihlášeno").into_response();
    };
    let can = Can { sync: u.allows("jobs:run"), users: u.allows("users:manage"), tokens: u.allows("tokens:manage") };
    Json(Me { name: u.name.clone(), role: u.role.label().to_string(), csrf: u.csrf.clone(), can }).into_response()
}

async fn overview(State(rt): State<Arc<Runtime>>) -> Response {
    match crate::overview::build(&rt, chrono::Local::now().date_naive()) {
        Ok(o) => Json(o).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

async fn nav_handler(State(rt): State<Arc<Runtime>>) -> Json<Vec<NavItem>> {
    Json(nav(&rt))
}

/// Routy API v1 a sestavené webové aplikace z adresáře `web_dir` (např. `web/dist`).
pub fn router(rt: Arc<Runtime>, web_dir: PathBuf) -> Router {
    let web = Arc::new(web_dir);
    let api = Router::new().route("/api/v1/me", get(me)).route("/api/v1/nav", get(nav_handler))
        .route("/api/v1/prehled", get(overview))
        .with_state(rt.clone())
        .merge(crate::activity_api::router(rt.clone()))
        .merge(crate::calendar_api::router(rt.clone()))
        .merge(crate::watch_api::router(rt.clone()))
        .merge(crate::admin_api::router(rt.clone()))
        .merge(crate::zones::router(rt));
    let app = Router::new()
        .route("/app", get(|| async { (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, "/app/")]) }))
        .route("/app/", get(index))
        .route("/app/{*path}", get(asset))
        .with_state(web);
    api.merge(app)
}

/// Adresa stránky ve webové aplikaci pro starou adresu (záložky, odkazy z dřívějších verzí).
pub fn app_path(path: &str) -> Option<String> {
    if let Some((_, new)) = PORTED.iter().find(|(old, _)| *old == path) {
        return Some(new.to_string());
    }
    let parts: Vec<&str> = path.trim_end_matches('/').split('/').skip(1).collect();
    match parts.as_slice() {
        ["aktivity", id] => Some(format!("/app/aktivity/{id}")),
        ["plan"] | ["plan", _] => Some("/app/kalendar".into()),
        _ => None,
    }
}

/// Přesměruje GET na staré HTML stránky (odstraněné v #81) do webové aplikace, i s parametry.
pub async fn legacy_redirect(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    if req.method() == axum::http::Method::GET || req.method() == axum::http::Method::HEAD {
        if let Some(new) = app_path(req.uri().path()) {
            let to = match req.uri().query() {
                Some(q) => format!("{new}?{q}"),
                None => new,
            };
            return axum::response::Redirect::permanent(&to).into_response();
        }
    }
    next.run(req).await
}

async fn index(State(dir): State<Arc<PathBuf>>) -> Response {
    file(&dir, "index.html").await
}

/// Soubor buildu; neznámá cesta bez přípony vrací `index.html` (směrování dělá aplikace).
async fn asset(State(dir): State<Arc<PathBuf>>, UrlPath(path): UrlPath<String>) -> Response {
    let Some(rel) = safe_rel(&path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if dir.join(&rel).is_file() {
        file(&dir, &rel.to_string_lossy()).await
    } else if rel.extension().is_none() {
        file(&dir, "index.html").await
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

/// Relativní cesta bez `..`, kořene a skrytých souborů.
fn safe_rel(path: &str) -> Option<PathBuf> {
    let p = Path::new(path);
    let ok = p.components().all(|c| matches!(c, Component::Normal(s) if !s.to_string_lossy().starts_with('.')));
    (ok && !path.is_empty()).then(|| p.to_path_buf())
}

fn mime(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "webmanifest" => "application/manifest+json",
        _ => "application/octet-stream",
    }
}

async fn file(dir: &Path, rel: &str) -> Response {
    match tokio::fs::read(dir.join(rel)).await {
        Ok(bytes) => {
            // soubory v assets/ mají v názvu otisk obsahu, index.html se musí načíst vždy znovu
            let cache = if rel.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
            let mut r = Response::new(Body::from(bytes));
            let h = r.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime(rel)));
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
            h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
            r
        }
        Err(_) if rel == "index.html" => {
            (StatusCode::SERVICE_UNAVAILABLE, "webová aplikace není sestavená (adresář RUNLAB_WEB)").into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn stare_adresy_do_aplikace() {
        use super::app_path;
        assert_eq!(app_path("/").as_deref(), Some("/app/"));
        assert_eq!(app_path("/activities").as_deref(), Some("/app/aktivity"));
        assert_eq!(app_path("/aktivity/garmin%3A1").as_deref(), Some("/app/aktivity/garmin%3A1"));
        assert_eq!(app_path("/aktivity/nova").as_deref(), Some("/app/aktivity/nova"));
        assert_eq!(app_path("/plan/x").as_deref(), Some("/app/kalendar"));
        assert_eq!(app_path("/m/sheet").as_deref(), Some("/app/m/sheet"));
        for keep in ["/m/sheet/data", "/m/sheet/import", "/api/v1/aktivity/x", "/app/aktivity", "/sync", "/login"] {
            assert_eq!(app_path(keep), None, "{keep}");
        }
    }

    use super::*;

    #[test]
    fn bezpecne_cesty() {
        assert!(safe_rel("assets/index-abc.js").is_some());
        assert!(safe_rel("aktivity/123").is_some());
        assert!(safe_rel("../etc/passwd").is_none());
        assert!(safe_rel("assets/../../x").is_none());
        assert!(safe_rel("/etc/passwd").is_none());
        assert!(safe_rel(".env").is_none());
        assert!(safe_rel("").is_none());
    }

    #[test]
    fn typy_souboru() {
        assert_eq!(mime("assets/a.js"), "text/javascript; charset=utf-8");
        assert_eq!(mime("index.html"), "text/html; charset=utf-8");
        assert_eq!(mime("x.bin"), "application/octet-stream");
    }

    #[tokio::test]
    async fn servirovani_buildu() {
        let dir = std::env::temp_dir().join(format!("runlab-web-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("index.html"), "<html>app</html>").unwrap();
        std::fs::write(dir.join("assets/a.js"), "x").unwrap();
        let st = State(Arc::new(dir.clone()));
        let r = asset(st.clone(), UrlPath("assets/a.js".into())).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert!(r.headers()[header::CACHE_CONTROL].to_str().unwrap().contains("immutable"));
        // cesta aplikace bez přípony → index.html
        let r = asset(st.clone(), UrlPath("aktivity/42".into())).await;
        assert_eq!(r.headers()[header::CONTENT_TYPE], "text/html; charset=utf-8");
        assert_eq!(asset(st.clone(), UrlPath("assets/chybi.js".into())).await.status(), StatusCode::NOT_FOUND);
        assert_eq!(asset(st, UrlPath("../x".into())).await.status(), StatusCode::NOT_FOUND);
        std::fs::remove_dir_all(dir).ok();
    }
}
