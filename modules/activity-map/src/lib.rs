//! Modul `activity-map`: mapa trasy v detailu aktivity (#55).
//!
//! Poskytovatel podkladů se volí v nastavení (`provider`): zatím `osm` (výchozí), Mapy.com (#58)
//! a Google (#59) přijdou. Mapu kreslí přibalený Leaflet, dlaždice OSM stahuje runlab sám
//! (`/m/activity-map/dlazdice/{z}/{x}/{y}`) a drží je v mezipaměti na disku, takže prohlížeč
//! s OSM nemluví a opakované zobrazení nic neposílá ven. Pravidla OSM pro dlaždice:
//! User-Agent s odkazem na projekt, nejvýš 2 souběžná stahování, mezipaměť (zde 30 dní), autorství.
use anyhow::{bail, Context, Result};
use axum::{
    extract::{Path as UrlPath, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use runlab_core::{
    module::{Capability, ConfigField, Manifest, Module, ModuleConfig, Widget},
    runtime::Runtime,
    web::{col_f64, esc},
};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::sync::Semaphore;

pub const ID: &str = "activity-map";
pub const OSM_TILES: &str = "https://tile.openstreetmap.org/{z}/{x}/{y}.png";
const USER_AGENT: &str = concat!("runlab/", env!("CARGO_PKG_VERSION"), " (self-hosted; +https://github.com/tomaszmek/runlab)");
/// Jak dlouho je dlaždice v mezipaměti čerstvá (OSM chce aspoň 7 dní).
const FRESH: Duration = Duration::from_secs(30 * 24 * 3600);
const MAX_ZOOM: u32 = 19;
const MAX_TILE_BYTES: usize = 2 * 1024 * 1024;
/// Nejvíc bodů trasy poslaných do stránky.
const MAX_POINTS: usize = 1500;

const LEAFLET_JS: &str = include_str!("../assets/leaflet.js");
const LEAFLET_CSS: &str = include_str!("../assets/leaflet.css");
const MAPA_JS: &str = include_str!("../assets/mapa.js");

static MANIFEST: Manifest = Manifest {
    id: ID,
    name: "Mapa trasy",
    description: "Mapa trasy v detailu aktivity. Podklady z OpenStreetMap stahuje runlab a ukládá do mezipaměti; prohlížeč s OSM nemluví.",
    version: 1,
    capabilities: &[Capability::View],
    config: &[
        ConfigField {
            key: "provider",
            label: "Mapové podklady (osm; seznam a google připravujeme)",
            env: "MAP_PROVIDER",
            secret: false,
            required: true,
            default: Some("osm"),
        },
        ConfigField {
            key: "tile_url",
            label: "Adresa dlaždic OSM ({z}/{x}/{y})",
            env: "MAP_TILE_URL",
            secret: false,
            required: true,
            default: Some(OSM_TILES),
        },
    ],
    permissions: &["activity-map:read"],
    nav: &[],
    default_enabled: true,
};

pub struct ActivityMap {
    http: reqwest::Client,
    /// Nejvýš 2 souběžná stahování z dlaždicového serveru.
    gate: Arc<Semaphore>,
}

impl ActivityMap {
    pub fn new() -> Result<Self> {
        Ok(ActivityMap {
            http: reqwest::Client::builder().user_agent(USER_AGENT).timeout(Duration::from_secs(15)).build()?,
            gate: Arc::new(Semaphore::new(2)),
        })
    }
}

/// Kontrola adresy dlaždic: http(s) a všechny tři zástupné značky.
pub fn check_tile_url(url: &str) -> Result<()> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        bail!("adresa dlaždic musí začínat https:// nebo http://");
    }
    for p in ["{z}", "{x}", "{y}"] {
        if !url.contains(p) {
            bail!("adresa dlaždic musí obsahovat {p}");
        }
    }
    Ok(())
}

/// Platná dlaždice: zoom 0–19, x i y v rozsahu 0..2^z.
pub fn valid_tile(z: u32, x: u32, y: u32) -> bool {
    z <= MAX_ZOOM && x < (1 << z) && y < (1 << z)
}

/// Soubor dlaždice v mezipaměti; složka podle otisku adresy, ať se různé servery nemíchají.
pub fn tile_path(cache: &Path, url: &str, z: u32, x: u32, y: u32) -> PathBuf {
    let h = Sha256::digest(url.as_bytes());
    let key: String = h.iter().take(6).map(|b| format!("{b:02x}")).collect();
    cache.join(key).join(z.to_string()).join(x.to_string()).join(format!("{y}.png"))
}

fn fresh(path: &Path) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < FRESH)
}

/// Dlaždice z mezipaměti, jinak ze serveru (a uloží se). Když server nejde, vrátí i prošlou z mezipaměti.
pub async fn tile(http: &reqwest::Client, gate: &Semaphore, cache: &Path, url: &str, z: u32, x: u32, y: u32) -> Result<Vec<u8>> {
    let path = tile_path(cache, url, z, x, y);
    if fresh(&path) {
        return Ok(std::fs::read(&path)?);
    }
    let src = url.replace("{z}", &z.to_string()).replace("{x}", &x.to_string()).replace("{y}", &y.to_string());
    let fetched: Result<Vec<u8>> = async {
        let _permit = gate.acquire().await?;
        let r = http.get(&src).send().await?;
        if !r.status().is_success() {
            bail!("dlaždicový server vrátil {}", r.status());
        }
        let ct = r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        if !ct.starts_with("image/") {
            bail!("dlaždicový server nevrátil obrázek ({ct})");
        }
        let b = r.bytes().await?;
        if b.len() > MAX_TILE_BYTES {
            bail!("dlaždice je moc velká");
        }
        Ok(b.to_vec())
    }
    .await;
    match fetched {
        Ok(b) => {
            let dir = path.parent().context("cesta dlaždice")?;
            std::fs::create_dir_all(dir)?;
            let tmp = dir.join(format!(".{y}.{}.tmp", std::process::id()));
            std::fs::write(&tmp, &b)?;
            std::fs::rename(&tmp, &path)?;
            Ok(b)
        }
        Err(_) if path.exists() => Ok(std::fs::read(&path)?),
        Err(e) => Err(e),
    }
}

/// Body trasy z časové řady: platné souřadnice (bez 0,0), zúžené na nejvýš `MAX_POINTS`.
pub fn route(lat: &[Option<f64>], lon: &[Option<f64>]) -> Vec<(f64, f64)> {
    let pts: Vec<(f64, f64)> = lat
        .iter()
        .zip(lon)
        .filter_map(|(a, b)| Some((a.filter(|v| v.is_finite())?, b.filter(|v| v.is_finite())?)))
        .filter(|(a, b)| a.abs() <= 90.0 && b.abs() <= 180.0 && !(*a == 0.0 && *b == 0.0))
        .collect();
    if pts.len() <= MAX_POINTS {
        return pts;
    }
    let step = pts.len().div_ceil(MAX_POINTS);
    let mut out: Vec<(f64, f64)> = pts.iter().step_by(step).copied().collect();
    if out.last() != pts.last() {
        out.push(*pts.last().unwrap());
    }
    out
}

pub fn panel_html(pts: &[(f64, f64)]) -> String {
    let json: String = pts.iter().map(|(a, b)| format!("[{a:.5},{b:.5}]")).collect::<Vec<_>>().join(",");
    let base = format!("/m/{ID}");
    format!(
        "<link rel=\"stylesheet\" href=\"{base}/static/leaflet.css\">\
         <div id=\"rl-mapa\" data-trasa=\"{}\" data-dlazdice=\"{base}/dlazdice\" style=\"height:380px;border:1px solid #ddd\"></div>\
         <script src=\"{base}/static/leaflet.js\"></script><script src=\"{base}/static/mapa.js\"></script>\
         <noscript><p class=\"mut\">Mapa potřebuje JavaScript.</p></noscript>",
        esc(&format!("[{json}]"))
    )
}

#[derive(Clone)]
struct Ctx {
    rt: Arc<Runtime>,
    http: reqwest::Client,
    gate: Arc<Semaphore>,
}

async fn tile_route(State(c): State<Ctx>, UrlPath((z, x, y)): UrlPath<(u32, u32, u32)>) -> Response {
    if !valid_tile(z, x, y) {
        return (StatusCode::NOT_FOUND, "neplatná dlaždice").into_response();
    }
    let url = c.rt.config(ID).get("tile_url").unwrap_or(OSM_TILES).to_string();
    let cache = c.rt.store.dir().join("cache").join(ID);
    match tile(&c.http, &c.gate, &cache, &url, z, x, y).await {
        Ok(b) => ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "private, max-age=86400")], b).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("dlaždici se nepodařilo načíst: {e:#}")).into_response(),
    }
}

fn asset(ct: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, ct), (header::CACHE_CONTROL, "private, max-age=86400")], body).into_response()
}

impl Module for ActivityMap {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn check(&self, cfg: &ModuleConfig) -> Result<()> {
        match cfg.get("provider").unwrap_or("osm") {
            "osm" => {}
            "seznam" => bail!("podklady Mapy.com (seznam) ještě nejsou hotové (#58)"),
            "google" => bail!("podklady Google ještě nejsou hotové (#59)"),
            p => bail!("neznámý poskytovatel map {p} (osm, seznam, google)"),
        }
        check_tile_url(cfg.get("tile_url").unwrap_or(OSM_TILES))
    }

    fn router(&self, rt: Arc<Runtime>) -> Option<Router> {
        let ctx = Ctx { rt, http: self.http.clone(), gate: self.gate.clone() };
        Some(
            Router::new()
                .route("/dlazdice/{z}/{x}/{y}", get(tile_route))
                .route("/static/leaflet.js", get(|| async { asset("text/javascript; charset=utf-8", LEAFLET_JS) }))
                .route("/static/leaflet.css", get(|| async { asset("text/css; charset=utf-8", LEAFLET_CSS) }))
                .route("/static/mapa.js", get(|| async { asset("text/javascript; charset=utf-8", MAPA_JS) }))
                .with_state(ctx),
        )
    }

    /// Webová aplikace kreslí trasu z časové řady jádra; modul dodá jen dlaždice (přes vlastní mezipaměť,
    /// prohlížeč tak nikdy nemluví s cizím serverem) a atribuci.
    fn activity_data(&self, rt: &Runtime, activity_id: &str) -> Option<serde_json::Value> {
        let st = rt.store.read_stream(activity_id).ok()??;
        if route(&col_f64(&st, "lat"), &col_f64(&st, "lon")).len() < 2 {
            return None;
        }
        let url = rt.config(ID).get("tile_url").unwrap_or(OSM_TILES).to_string();
        let attribution = if url == OSM_TILES { "© přispěvatelé OpenStreetMap" } else { "mapové podklady: vlastní server" };
        Some(serde_json::json!({ "tiles": format!("/m/{ID}/dlazdice/{{z}}/{{x}}/{{y}}"), "attribution": attribution, "max_zoom": MAX_ZOOM }))
    }

    fn activity_panels(&self, rt: &Runtime, activity_id: &str) -> Vec<Widget> {
        let Ok(Some(st)) = rt.store.read_stream(activity_id) else { return vec![] };
        let pts = route(&col_f64(&st, "lat"), &col_f64(&st, "lon"));
        if pts.len() < 2 {
            return vec![];
        }
        vec![Widget { title: "Mapa".into(), html: panel_html(&pts), permission: Some("activity-map:read") }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("runlab-map-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn dlazdice_a_adresa() {
        assert!(valid_tile(0, 0, 0) && valid_tile(19, 524_287, 1));
        assert!(!valid_tile(20, 0, 0) && !valid_tile(2, 4, 0) && !valid_tile(2, 0, 4));
        assert!(check_tile_url(OSM_TILES).is_ok());
        assert!(check_tile_url("ftp://x/{z}/{x}/{y}").is_err());
        assert!(check_tile_url("https://x/{z}/{x}").is_err());
        let a = tile_path(Path::new("/c"), OSM_TILES, 3, 4, 5);
        assert!(a.ends_with("3/4/5.png"));
        assert_ne!(a, tile_path(Path::new("/c"), "https://jiny/{z}/{x}/{y}", 3, 4, 5), "servery se nemíchají");
    }

    #[test]
    fn nastaveni_poskytovatele() {
        let m = ActivityMap::new().unwrap();
        let cfg = |p: &str| {
            let stored = std::collections::BTreeMap::from([("provider".to_string(), p.to_string())]);
            ModuleConfig::resolve(&MANIFEST, Some(&stored), &|_| None)
        };
        assert!(m.check(&cfg("osm")).is_ok());
        assert!(m.check(&cfg("seznam")).unwrap_err().to_string().contains("#58"));
        assert!(m.check(&cfg("google")).unwrap_err().to_string().contains("#59"));
        assert!(m.check(&cfg("bing")).is_err());
    }

    #[test]
    fn trasa() {
        let lat = vec![Some(50.0), None, Some(0.0), Some(50.1), Some(95.0), Some(f64::NAN)];
        let lon = vec![Some(14.0), Some(14.0), Some(0.0), Some(14.1), Some(14.0), Some(14.0)];
        assert_eq!(route(&lat, &lon), vec![(50.0, 14.0), (50.1, 14.1)]);
        let many: Vec<Option<f64>> = (0..4000).map(|i| Some(50.0 + i as f64 * 1e-5)).collect();
        let r = route(&many, &vec![Some(14.0); 4000]);
        assert!(r.len() <= MAX_POINTS + 1);
        assert_eq!(r.last().unwrap().0, 50.0 + 3999.0 * 1e-5, "konec trasy zůstane");
        let h = panel_html(&[(50.0, 14.0), (50.1, 14.1)]);
        assert!(h.contains("data-trasa=\"[[50.00000,14.00000],[50.10000,14.10000]]\""));
        assert!(h.contains("/m/activity-map/static/leaflet.js"));
    }

    #[tokio::test]
    async fn dlazdice_pres_mezipamet() {
        static HITS: AtomicUsize = AtomicUsize::new(0);
        let app = Router::new()
            .route(
                "/{z}/{x}/{y}",
                get(|UrlPath((z, _, _)): UrlPath<(u32, u32, String)>| async move {
                    HITS.fetch_add(1, Ordering::SeqCst);
                    if z == 7 {
                        return (StatusCode::OK, [(header::CONTENT_TYPE, "text/html")], b"<html>".to_vec());
                    }
                    (StatusCode::OK, [(header::CONTENT_TYPE, "image/png")], b"PNGDATA".to_vec())
                }),
            )
            .route("/chyba/{z}/{x}/{y}", get(|| async { StatusCode::SERVICE_UNAVAILABLE }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

        let m = ActivityMap::new().unwrap();
        let cache = tmp("cache");
        let url = format!("http://{addr}/{{z}}/{{x}}/{{y}}.png");
        let b = tile(&m.http, &m.gate, &cache, &url, 3, 1, 2).await.unwrap();
        assert_eq!(b, b"PNGDATA");
        let b = tile(&m.http, &m.gate, &cache, &url, 3, 1, 2).await.unwrap();
        assert_eq!(b, b"PNGDATA");
        assert_eq!(HITS.load(Ordering::SeqCst), 1, "druhé zobrazení z mezipaměti");
        assert!(tile(&m.http, &m.gate, &cache, &url, 7, 1, 2).await.is_err(), "ne-obrázek se neuloží");
        assert!(!tile_path(&cache, &url, 7, 1, 2).exists());

        // nedostupný server: prošlá dlaždice z mezipaměti, jinak chyba
        let bad = format!("http://{addr}/chyba/{{z}}/{{x}}/{{y}}");
        assert!(tile(&m.http, &m.gate, &cache, &bad, 3, 1, 2).await.is_err());
        let p = tile_path(&cache, &bad, 3, 1, 2);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"STARA").unwrap();
        let old = std::fs::File::options().write(true).open(&p).unwrap();
        old.set_modified(SystemTime::now() - FRESH - Duration::from_secs(60)).unwrap();
        assert_eq!(tile(&m.http, &m.gate, &cache, &bad, 3, 1, 2).await.unwrap(), b"STARA");
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn panel_z_casove_rady() {
        use polars::prelude::*;
        use runlab_core::store::Store;
        let d = tmp("panel");
        let store = Store::open(&d).unwrap();
        let id = "garmin-bridge:5";
        let df = df!("athlete_id" => [1i64, 1, 1], "activity_id" => [id, id, id], "t" => [0.0, 5.0, 10.0],
                     "lat" => [Some(50.0), Some(50.001), None], "lon" => [Some(14.0), Some(14.001), Some(14.0)])
        .unwrap();
        store.write_stream(id, df).unwrap();
        let rt = Runtime::with_env(store, vec![Arc::new(ActivityMap::new().unwrap())], Box::new(|_| None)).unwrap();
        let m = ActivityMap::new().unwrap();
        let w = m.activity_panels(&rt, id);
        assert_eq!(w.len(), 1);
        assert!(w[0].html.contains("[50.00100,14.00100]"));
        assert!(m.activity_panels(&rt, "garmin-bridge:neni").is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
