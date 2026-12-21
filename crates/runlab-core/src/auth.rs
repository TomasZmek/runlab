//! Řízení přístupu (docs/BLUEPRINT.md kap. 6): uživatelé, role, relace, CSRF a první spuštění.
//!
//! Vše jde přes jednu vrstvu [`protect`]: přihlášení, oprávnění podle cesty, CSRF a limity pokusů.
//! Handlery jádra ani modulů přihlášení neřeší; aktuálního uživatele najdou přes [`current`].
//! Uživatelé a relace leží v `data/auth/` (JSON, práva jen pro vlastníka), hesla jako Argon2id,
//! z tokenu relace se ukládá jen otisk SHA-256.
use crate::web::{self, esc};
use anyhow::{anyhow, bail, Context, Result};
use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    body::{to_bytes, Body},
    extract::{ConnectInfo, Form, Path as UrlPath, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Router,
};
use rand::{rngs::OsRng, Rng, RngCore};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::SystemTime,
};

pub const COOKIE: &str = "runlab_session";
const SESSION_SECS: i64 = 30 * 24 * 3600;
const MAX_FAILED: u32 = 5;
const LOCK_SECS: i64 = 15 * 60;
const IP_MAX_FAILED: u32 = 20;
const MIN_PASSWORD: usize = 10;
const MAX_FORM: usize = 1 << 20;

// ---------- role a oprávnění ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    Athlete,
    Coach,
    Viewer,
}

/// Oprávnění ke čtení nastavení, která nepatří trenérce ani divákovi.
const SETTINGS_READ: &[&str] = &["modules:read", "jobs:read"];

impl Role {
    pub const ALL: [Role; 4] = [Role::Admin, Role::Athlete, Role::Coach, Role::Viewer];

    pub fn as_str(self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::Athlete => "athlete",
            Role::Coach => "coach",
            Role::Viewer => "viewer",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Role::Admin => "správce",
            Role::Athlete => "sportovec",
            Role::Coach => "trenér",
            Role::Viewer => "jen čtení",
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.as_str() == s)
    }

    /// Má role oprávnění tvaru `oblast:akce`? (BLUEPRINT kap. 6.2)
    pub fn allows(self, perm: &str) -> bool {
        let read = perm.ends_with(":read") && !SETTINGS_READ.contains(&perm);
        match self {
            Role::Admin => true,
            Role::Athlete => !perm.ends_with(":manage") && perm != "data:delete",
            Role::Coach => read || perm == "plan:write" || perm == "comments:write",
            Role::Viewer => read,
        }
    }
}

/// Oprávnění, které vyžaduje požadavek (centrální tabulka; `None` = stačí být přihlášený).
/// Routy modulů `/m/<id>/…` chtějí `<id>:read` pro čtení a `<id>:write` pro zápis.
pub fn required_permission(method: &Method, path: &str) -> Option<String> {
    let read = method == Method::GET || method == Method::HEAD;
    let p = |s: &str| Some(s.to_string());
    match path {
        "/" | "/activities" | "/api/volume" => p("activities:read"),
        "/ucet" | "/odhlasit" => None,
        "/moduly" if read => p("modules:read"),
        "/joby" if read => p("jobs:read"),
        "/sync" => p("jobs:run"),
        _ if path.starts_with("/moduly") => p("modules:manage"),
        _ if path.starts_with("/joby/") => p("jobs:run"),
        _ if path.starts_with("/uzivatele") => p("users:manage"),
        _ if path.starts_with("/m/") => {
            let id = path[3..].split('/').next().unwrap_or("");
            Some(format!("{id}:{}", if read { "read" } else { "write" }))
        }
        _ if read => None,
        _ => p("data:write"),
    }
}

// ---------- aktuální uživatel ----------

#[derive(Clone, Debug)]
pub struct CurrentUser {
    pub name: String,
    pub role: Role,
    pub csrf: String,
}

tokio::task_local! {
    static CURRENT: CurrentUser;
}

/// Přihlášený uživatel aktuálního požadavku (mimo [`protect`] `None`).
pub fn current() -> Option<CurrentUser> {
    CURRENT.try_with(|u| u.clone()).ok()
}

/// Smí aktuální uživatel `perm`? Bez přihlášení (testy, nástroje) vrací `true`: vynucuje to [`protect`],
/// tohle slouží jen ke skrytí odkazů a widgetů.
pub fn may(perm: &str) -> bool {
    current().is_none_or(|u| u.role.allows(perm))
}

// ---------- úložiště ----------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct User {
    pub name: String,
    password: String,
    pub role: Role,
    pub active: bool,
    #[serde(default)]
    failed: u32,
    #[serde(default)]
    locked_until: i64,
    #[serde(default)]
    pub created: i64,
}

impl User {
    pub fn locked(&self) -> bool {
        self.locked_until > now()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Session {
    user: String,
    csrf: String,
    created: i64,
}

/// JSON soubor s cache podle času změny: změnu z jiného procesu (`runlab admin …`) hned uvidíme.
struct JsonFile<T> {
    path: PathBuf,
    cache: Mutex<(Option<SystemTime>, T)>,
}

impl<T: Serialize + DeserializeOwned + Default + Clone> JsonFile<T> {
    fn new(path: PathBuf) -> Self {
        JsonFile { path, cache: Mutex::new((None, T::default())) }
    }

    fn mtime(&self) -> Option<SystemTime> {
        std::fs::metadata(&self.path).and_then(|m| m.modified()).ok()
    }

    fn load(&self) -> Result<T> {
        let mut c = self.cache.lock().unwrap();
        let mt = self.mtime();
        if mt.is_some() && mt != c.0 {
            let raw = std::fs::read(&self.path).with_context(|| format!("čtení {}", self.path.display()))?;
            *c = (mt, serde_json::from_slice(&raw).with_context(|| format!("formát {}", self.path.display()))?);
        } else if mt.is_none() {
            *c = (None, T::default());
        }
        Ok(c.1.clone())
    }

    /// Načte, upraví a atomicky uloží (tmp + rename, práva 0600).
    fn update<R>(&self, f: impl FnOnce(&mut T) -> Result<R>) -> Result<R> {
        let mut v = self.load()?;
        let r = f(&mut v)?;
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&v)?)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&tmp, &self.path)?;
        *self.cache.lock().unwrap() = (self.mtime(), v);
        Ok(r)
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    OsRng.fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Čitelný náhodný řetězec (bez 0/O/1/l), pro jednorázový kód a vygenerovaná hesla.
fn random_readable(len: usize) -> String {
    const A: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    (0..len).map(|_| A[OsRng.gen_range(0..A.len())] as char).collect()
}

fn digest(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|x| format!("{x:02x}")).collect()
}

fn hash_password(pw: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Ok(Argon2::default().hash_password(pw.as_bytes(), &salt).map_err(|e| anyhow!("hash hesla: {e}"))?.to_string())
}

fn verify_password(pw: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok())
}

/// Hash pro neexistujícího uživatele, ať odpověď trvá stejně dlouho a neprozradí, zda jméno existuje.
fn dummy_hash() -> &'static str {
    static H: OnceLock<String> = OnceLock::new();
    H.get_or_init(|| hash_password("neexistujici-uzivatel").unwrap_or_default())
}

fn check_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 32
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c));
    if !ok {
        bail!("jméno: 1–32 znaků, malá písmena bez diakritiky, číslice, . _ -");
    }
    Ok(())
}

fn check_password(pw: &str) -> Result<()> {
    if pw.chars().count() < MIN_PASSWORD {
        bail!("heslo musí mít aspoň {MIN_PASSWORD} znaků");
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
pub enum LoginError {
    /// Špatné jméno nebo heslo (záměrně nerozlišujeme).
    Invalid,
    Locked,
    Blocked,
    TooManyAttempts,
}

pub struct Auth {
    users: JsonFile<Vec<User>>,
    sessions: JsonFile<HashMap<String, Session>>,
    setup_code: Mutex<Option<String>>,
    ip_failures: Mutex<HashMap<String, (u32, i64)>>,
}

impl Auth {
    /// Otevře `data/auth/` (vytvoří ji).
    pub fn open(dir: &Path) -> Result<Arc<Self>> {
        std::fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(Arc::new(Auth {
            users: JsonFile::new(dir.join("users.json")),
            sessions: JsonFile::new(dir.join("sessions.json")),
            setup_code: Mutex::new(None),
            ip_failures: Mutex::new(HashMap::new()),
        }))
    }

    pub fn users(&self) -> Result<Vec<User>> {
        self.users.load()
    }

    pub fn has_users(&self) -> bool {
        self.users.load().is_ok_and(|u| !u.is_empty())
    }

    /// Jednorázový kód pro vytvoření prvního admina; `None`, pokud už uživatel existuje.
    /// Aplikace ho při startu vypíše do logu kontejneru.
    pub fn setup_code(&self) -> Option<String> {
        if self.has_users() {
            return None;
        }
        let mut c = self.setup_code.lock().unwrap();
        Some(c.get_or_insert_with(|| random_readable(12)).clone())
    }

    /// Vytvoří prvního admina, jen se správným jednorázovým kódem.
    pub fn setup_admin(&self, code: &str, name: &str, password: &str) -> Result<()> {
        let expected = self.setup_code().ok_or_else(|| anyhow!("správce už existuje"))?;
        if !constant_eq(code.trim(), &expected) {
            bail!("neplatný jednorázový kód");
        }
        self.create_user(name, password, Role::Admin)?;
        *self.setup_code.lock().unwrap() = None;
        Ok(())
    }

    pub fn create_user(&self, name: &str, password: &str, role: Role) -> Result<()> {
        check_name(name)?;
        check_password(password)?;
        let hash = hash_password(password)?;
        self.users.update(|users| {
            if users.iter().any(|u| u.name == name) {
                bail!("uživatel {name} už existuje");
            }
            users.push(User { name: name.into(), password: hash, role, active: true, failed: 0, locked_until: 0, created: now() });
            Ok(())
        })
    }

    /// Změna role nebo stavu; v systému musí vždy zůstat aspoň jeden aktivní správce.
    pub fn update_user(&self, name: &str, role: Option<Role>, active: Option<bool>) -> Result<()> {
        self.users.update(|users| {
            let u = users.iter_mut().find(|u| u.name == name).ok_or_else(|| anyhow!("neznámý uživatel {name}"))?;
            if let Some(r) = role {
                u.role = r;
            }
            if let Some(a) = active {
                u.active = a;
                if a {
                    u.failed = 0;
                    u.locked_until = 0;
                }
            }
            if !users.iter().any(|u| u.active && u.role == Role::Admin) {
                bail!("musí zůstat aspoň jeden aktivní správce");
            }
            Ok(())
        })?;
        if active == Some(false) {
            self.drop_sessions(name)?;
        }
        Ok(())
    }

    /// Nastaví heslo, zruší zámek a odhlásí všechny relace uživatele.
    pub fn set_password(&self, name: &str, password: &str) -> Result<()> {
        check_password(password)?;
        let hash = hash_password(password)?;
        self.users.update(|users| {
            let u = users.iter_mut().find(|u| u.name == name).ok_or_else(|| anyhow!("neznámý uživatel {name}"))?;
            u.password = hash;
            u.failed = 0;
            u.locked_until = 0;
            Ok(())
        })?;
        self.drop_sessions(name)
    }

    /// Vygeneruje nové heslo (pro `runlab admin reset-password` a správce na webu) a vrátí ho.
    pub fn reset_password(&self, name: &str) -> Result<String> {
        let pw = random_readable(16);
        self.set_password(name, &pw)?;
        Ok(pw)
    }

    pub fn change_own_password(&self, name: &str, old: &str, new: &str) -> Result<()> {
        let u = self.users.load()?.into_iter().find(|u| u.name == name).ok_or_else(|| anyhow!("neznámý uživatel"))?;
        if !verify_password(old, &u.password) {
            bail!("současné heslo nesouhlasí");
        }
        self.set_password(name, new)
    }

    fn drop_sessions(&self, name: &str) -> Result<()> {
        self.sessions.update(|s| {
            s.retain(|_, v| v.user != name);
            Ok(())
        })
    }

    /// Přihlášení; při úspěchu vrátí token relace (do cookie, uloží se jen jeho otisk).
    pub fn login(&self, name: &str, password: &str, ip: &str) -> Result<String, LoginError> {
        let t = now();
        {
            let mut f = self.ip_failures.lock().unwrap();
            f.retain(|_, (_, since)| t - *since < LOCK_SECS);
            if f.get(ip).is_some_and(|(n, _)| *n >= IP_MAX_FAILED) {
                return Err(LoginError::TooManyAttempts);
            }
        }
        let fail = |e: LoginError| {
            let mut f = self.ip_failures.lock().unwrap();
            let entry = f.entry(ip.to_string()).or_insert((0, t));
            entry.0 += 1;
            Err(e)
        };
        let users = self.users.load().map_err(|_| LoginError::Invalid)?;
        let Some(user) = users.into_iter().find(|u| u.name == name) else {
            verify_password(password, dummy_hash());
            return fail(LoginError::Invalid);
        };
        if user.locked() {
            return fail(LoginError::Locked);
        }
        if !verify_password(password, &user.password) {
            let _ = self.users.update(|users| {
                if let Some(u) = users.iter_mut().find(|u| u.name == name) {
                    u.failed += 1;
                    if u.failed >= MAX_FAILED {
                        u.failed = 0;
                        u.locked_until = t + LOCK_SECS;
                    }
                }
                Ok(())
            });
            return fail(LoginError::Invalid);
        }
        if !user.active {
            return fail(LoginError::Blocked);
        }
        if user.failed > 0 {
            let _ = self.users.update(|users| {
                if let Some(u) = users.iter_mut().find(|u| u.name == name) {
                    u.failed = 0;
                }
                Ok(())
            });
        }
        let token = random_hex(32);
        let session = Session { user: user.name, csrf: random_hex(16), created: t };
        self.sessions
            .update(|s| {
                s.retain(|_, v| t - v.created < SESSION_SECS);
                s.insert(digest(&token), session);
                Ok(())
            })
            .map_err(|_| LoginError::Invalid)?;
        Ok(token)
    }

    pub fn logout(&self, token: &str) {
        let _ = self.sessions.update(|s| {
            s.remove(&digest(token));
            Ok(())
        });
    }

    /// Uživatel platné relace (aktivní, relace neprošlá).
    pub fn session(&self, token: &str) -> Option<CurrentUser> {
        let s = self.sessions.load().ok()?.get(&digest(token))?.clone();
        if now() - s.created >= SESSION_SECS {
            return None;
        }
        let u = self.users.load().ok()?.into_iter().find(|u| u.name == s.user && u.active)?;
        Some(CurrentUser { name: u.name, role: u.role, csrf: s.csrf })
    }
}

fn constant_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ---------- HTTP vrstva ----------

fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|kv| {
        let (k, v) = kv.trim().split_once('=')?;
        (k == name).then(|| v.to_string())
    })
}

fn client_ip(req: &Request) -> String {
    req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip().to_string()).unwrap_or_else(|| "neznama".into())
}

fn https(headers: &HeaderMap) -> bool {
    headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) == Some("https")
}

fn session_cookie(value: &str, max_age: i64, secure: bool) -> HeaderValue {
    let s = format!(
        "{COOKIE}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{}",
        if secure { "; Secure" } else { "" }
    );
    HeaderValue::from_str(&s).expect("cookie je ASCII")
}

fn wants_html(req: &Request) -> bool {
    req.method() == Method::GET && req.headers().get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_none_or(|a| a.contains("text/html") || a.contains("*/*"))
}

/// Bezpečný cíl přesměrování po přihlášení (jen cesta v rámci aplikace).
fn safe_next(next: Option<&str>) -> String {
    match next {
        Some(n) if n.starts_with('/') && !n.starts_with("//") && !n.contains('\\') => n.to_string(),
        _ => "/".into(),
    }
}

fn forbidden(msg: &str) -> Response {
    (StatusCode::FORBIDDEN, auth_page("Přístup odepřen", format!("<p>{}</p><p><a href=\"/\">Zpět</a></p>", esc(msg))))
        .into_response()
}

const PUBLIC: &[&str] = &["/login", "/prvni-spusteni", "/health"];

/// Vykreslí stránku s menu aplikace (typicky `Runtime::page`).
pub type PageFn = Arc<dyn Fn(&str, String) -> Html<String> + Send + Sync>;

/// Stav přihlašovacích rout: úložiště účtů a vykreslení stránek s menu aplikace.
pub struct Ctx {
    auth: Arc<Auth>,
    page: PageFn,
}

impl std::ops::Deref for Ctx {
    type Target = Auth;
    fn deref(&self) -> &Auth {
        &self.auth
    }
}

impl Ctx {
    fn page(&self, title: &str, body: String) -> Html<String> {
        (self.page)(title, body)
    }
}

/// Celá aplikace za přihlášením: přidá přihlašovací routy a vrstvu, která kontroluje relaci,
/// oprávnění ([`required_permission`]) a CSRF token u všech zápisů.
pub fn protect(auth: Arc<Auth>, page: PageFn, app: Router) -> Router {
    let cx = Arc::new(Ctx { auth, page });
    let public = Router::new()
        .route("/login", get(login_page).post(login_submit))
        .route("/prvni-spusteni", get(setup_page).post(setup_submit))
        .route("/odhlasit", post(logout))
        .route("/ucet", get(account_page).post(account_submit))
        .route("/uzivatele", get(users_page).post(user_create))
        .route("/uzivatele/{name}/{action}", post(user_action))
        .with_state(cx.clone());
    public.merge(app).layer(middleware::from_fn_with_state(cx, guard))
}

async fn guard(State(auth): State<Arc<Ctx>>, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    if PUBLIC.contains(&path.as_str()) {
        return next.run(req).await;
    }
    if !auth.has_users() {
        return if wants_html(&req) {
            Redirect::to("/prvni-spusteni").into_response()
        } else {
            (StatusCode::UNAUTHORIZED, "nejdřív vytvoř správce na /prvni-spusteni").into_response()
        };
    }
    let Some(user) = cookie(req.headers(), COOKIE).and_then(|t| auth.session(&t)) else {
        return if wants_html(&req) {
            let target = req.uri().path_and_query().map(|p| p.as_str()).unwrap_or("/");
            let next: String = form_urlencoded::byte_serialize(target.as_bytes()).collect();
            Redirect::to(&format!("/login?next={next}")).into_response()
        } else {
            (StatusCode::UNAUTHORIZED, "nepřihlášeno").into_response()
        };
    };
    if let Some(p) = required_permission(req.method(), &path) {
        if !user.role.allows(&p) {
            return forbidden(&format!("Role {} nemá oprávnění {p}.", user.role.label()));
        }
    }
    let req = if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        req
    } else {
        match check_csrf(req, &user.csrf).await {
            Ok(r) => r,
            Err(resp) => return resp,
        }
    };
    CURRENT.scope(user, next.run(req)).await
}

/// CSRF: formulář nese pole `csrf` (doplní ho [`web::page`]), jiné požadavky hlavičku `X-CSRF-Token`.
/// Pole se z formuláře odebere, handlery ho nevidí.
async fn check_csrf(req: Request, expected: &str) -> Result<Request, Response> {
    let bad = || forbidden("Formulář vypršel nebo nepochází z této aplikace (CSRF). Načti stránku znovu.");
    let is_form = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|c| c.starts_with("application/x-www-form-urlencoded"));
    if !is_form {
        let ok = req.headers().get("x-csrf-token").and_then(|v| v.to_str().ok()).is_some_and(|t| constant_eq(t, expected));
        return if ok { Ok(req) } else { Err(bad()) };
    }
    let (mut parts, body) = req.into_parts();
    let bytes = to_bytes(body, MAX_FORM).await.map_err(|_| (StatusCode::PAYLOAD_TOO_LARGE, "formulář je moc velký").into_response())?;
    let mut ok = false;
    let mut rest = form_urlencoded::Serializer::new(String::new());
    for (k, v) in form_urlencoded::parse(&bytes) {
        if k == "csrf" {
            ok |= constant_eq(&v, expected);
        } else {
            rest.append_pair(&k, &v);
        }
    }
    if !ok {
        return Err(bad());
    }
    let body = rest.finish();
    parts.headers.insert(header::CONTENT_LENGTH, HeaderValue::from(body.len()));
    Ok(Request::from_parts(parts, Body::from(body)))
}

// ---------- stránky ----------

/// Stránka bez menu (přihlášení, první spuštění, chyby).
fn auth_page(title: &str, body: String) -> Html<String> {
    web::page(&[], title, body)
}

#[derive(Deserialize)]
struct NextQ {
    next: Option<String>,
}

fn login_form(next: &str, msg: Option<&str>) -> Html<String> {
    let msg = msg.map(|m| format!("<p class=\"err\">{}</p>", esc(m))).unwrap_or_default();
    auth_page(
        "Přihlášení",
        format!(
            "<h2>Přihlášení</h2>{msg}<form method=\"post\" action=\"/login\">\
             <input type=\"hidden\" name=\"next\" value=\"{}\">\
             <p><label>Jméno<br><input name=\"name\" autocomplete=\"username\" autofocus required></label></p>\
             <p><label>Heslo<br><input name=\"password\" type=\"password\" autocomplete=\"current-password\" required></label></p>\
             <p><button>Přihlásit</button></p></form>",
            esc(next)
        ),
    )
}

async fn login_page(State(auth): State<Arc<Ctx>>, Query(q): Query<NextQ>) -> Response {
    if !auth.has_users() {
        return Redirect::to("/prvni-spusteni").into_response();
    }
    login_form(&safe_next(q.next.as_deref()), None).into_response()
}

async fn login_submit(State(auth): State<Arc<Ctx>>, req: Request) -> Response {
    let ip = client_ip(&req);
    let secure = https(req.headers());
    let Ok(Form(f)) = Form::<BTreeMap<String, String>>::from_request_ext(req).await else {
        return (StatusCode::BAD_REQUEST, "chybný formulář").into_response();
    };
    let get = |k: &str| f.get(k).map(String::as_str).unwrap_or("");
    let next = safe_next(f.get("next").map(String::as_str));
    match auth.login(get("name").trim(), get("password"), &ip) {
        Ok(token) => {
            let mut r = Redirect::to(&next).into_response();
            r.headers_mut().insert(header::SET_COOKIE, session_cookie(&token, SESSION_SECS, secure));
            r
        }
        Err(e) => {
            // zpomalení každého neúspěchu
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let msg = match e {
                LoginError::Invalid => "Špatné jméno nebo heslo.",
                LoginError::Locked => "Účet je po opakovaných pokusech dočasně zablokovaný, zkus to za 15 minut.",
                LoginError::Blocked => "Účet je zablokovaný.",
                LoginError::TooManyAttempts => "Příliš mnoho neúspěšných pokusů, zkus to za 15 minut.",
            };
            (StatusCode::UNAUTHORIZED, login_form(&next, Some(msg))).into_response()
        }
    }
}

trait FromRequestExt: Sized {
    async fn from_request_ext(req: Request) -> Result<Self, Response>;
}

impl FromRequestExt for Form<BTreeMap<String, String>> {
    async fn from_request_ext(req: Request) -> Result<Self, Response> {
        use axum::extract::FromRequest;
        Form::from_request(req, &()).await.map_err(IntoResponse::into_response)
    }
}

async fn logout(State(auth): State<Arc<Ctx>>, headers: HeaderMap) -> Response {
    if let Some(t) = cookie(&headers, COOKIE) {
        auth.logout(&t);
    }
    let mut r = Redirect::to("/login").into_response();
    r.headers_mut().insert(header::SET_COOKIE, session_cookie("", 0, https(&headers)));
    r
}

fn setup_form(msg: Option<&str>) -> Html<String> {
    let msg = msg.map(|m| format!("<p class=\"err\">{}</p>", esc(m))).unwrap_or_default();
    auth_page(
        "První spuštění",
        format!(
            "<h2>První spuštění: vytvoření správce</h2>{msg}\
             <p class=\"mut\">Jednorázový kód najdeš v logu kontejneru runlab (řádek „jednorázový kód“).</p>\
             <form method=\"post\" action=\"/prvni-spusteni\">\
             <p><label>Jednorázový kód<br><input name=\"code\" autocomplete=\"off\" required></label></p>\
             <p><label>Jméno<br><input name=\"name\" autocomplete=\"username\" required></label></p>\
             <p><label>Heslo (aspoň {MIN_PASSWORD} znaků)<br><input name=\"password\" type=\"password\" autocomplete=\"new-password\" required></label></p>\
             <p><label>Heslo znovu<br><input name=\"password2\" type=\"password\" autocomplete=\"new-password\" required></label></p>\
             <p><button>Vytvořit správce</button></p></form>"
        ),
    )
}

async fn setup_page(State(auth): State<Arc<Ctx>>) -> Response {
    if auth.has_users() {
        return Redirect::to("/login").into_response();
    }
    setup_form(None).into_response()
}

async fn setup_submit(State(auth): State<Arc<Ctx>>, Form(f): Form<BTreeMap<String, String>>) -> Response {
    if auth.has_users() {
        return Redirect::to("/login").into_response();
    }
    let get = |k: &str| f.get(k).map(String::as_str).unwrap_or("");
    let res = if get("password") != get("password2") {
        Err(anyhow!("hesla se neshodují"))
    } else {
        auth.setup_admin(get("code"), get("name").trim(), get("password"))
    };
    match res {
        Ok(()) => Redirect::to("/login").into_response(),
        Err(e) => {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            (StatusCode::BAD_REQUEST, setup_form(Some(&format!("{e:#}")))).into_response()
        }
    }
}

async fn account_page(State(auth): State<Arc<Ctx>>) -> Html<String> {
    account_view(&auth, None)
}

fn account_view(cx: &Ctx, msg: Option<(&str, bool)>) -> Html<String> {
    let u = current().map(|u| (u.name, u.role.label())).unwrap_or_default();
    let msg = msg.map(|(m, ok)| format!("<p class=\"{}\">{}</p>", if ok { "ok" } else { "err" }, esc(m))).unwrap_or_default();
    cx.page(
        "Účet",
        format!(
            "<h2>Účet</h2><p>Přihlášen jako <b>{}</b> ({})</p>{msg}<h3>Změna hesla</h3>\
             <form method=\"post\" action=\"/ucet\">\
             <p><label>Současné heslo<br><input name=\"old\" type=\"password\" autocomplete=\"current-password\" required></label></p>\
             <p><label>Nové heslo (aspoň {MIN_PASSWORD} znaků)<br><input name=\"new\" type=\"password\" autocomplete=\"new-password\" required></label></p>\
             <p><label>Nové heslo znovu<br><input name=\"new2\" type=\"password\" autocomplete=\"new-password\" required></label></p>\
             <p><button>Změnit heslo</button></p></form>\
             <p class=\"mut\">Po změně hesla se odhlásí všechna zařízení.</p>",
            esc(&u.0),
            u.1
        ),
    )
}

async fn account_submit(State(auth): State<Arc<Ctx>>, Form(f): Form<BTreeMap<String, String>>) -> Response {
    let Some(u) = current() else { return Redirect::to("/login").into_response() };
    let get = |k: &str| f.get(k).map(String::as_str).unwrap_or("");
    let res = if get("new") != get("new2") {
        Err(anyhow!("nová hesla se neshodují"))
    } else {
        auth.change_own_password(&u.name, get("old"), get("new"))
    };
    match res {
        Ok(()) => Redirect::to("/login").into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, account_view(&auth, Some((&format!("{e:#}"), false)))).into_response(),
    }
}

fn role_select(name: &str, selected: Role) -> String {
    let opts: String = Role::ALL
        .iter()
        .map(|r| {
            format!("<option value=\"{}\"{}>{}</option>", r.as_str(), if *r == selected { " selected" } else { "" }, r.label())
        })
        .collect();
    format!("<select name=\"{name}\">{opts}</select>")
}

fn users_view(auth: &Ctx, msg: Option<(String, bool)>) -> Html<String> {
    let mut b = String::from("<h2>Uživatelé</h2>");
    if let Some((m, ok)) = msg {
        b += &format!("<p class=\"{}\">{}</p>", if ok { "ok" } else { "err" }, esc(&m));
    }
    b += "<table><tr><th class=\"l\">Jméno</th><th class=\"l\">Role</th><th class=\"l\">Stav</th><th></th></tr>";
    for u in auth.users().unwrap_or_default() {
        let n = esc(&u.name);
        let state = if !u.active {
            "zablokovaný"
        } else if u.locked() {
            "dočasně zamčený"
        } else {
            "aktivní"
        };
        let toggle = if u.active { ("zablokovat", "Zablokovat") } else { ("odblokovat", "Odblokovat") };
        b += &format!(
            "<tr><td class=\"l\">{n}</td><td class=\"l\"><form method=\"post\" action=\"/uzivatele/{n}/role\" style=\"display:inline\">{} <button>Uložit</button></form></td>\
             <td class=\"l\">{state}</td><td>\
             <form method=\"post\" action=\"/uzivatele/{n}/{}\" style=\"display:inline\"><button>{}</button></form> \
             <form method=\"post\" action=\"/uzivatele/{n}/heslo\" style=\"display:inline\"><button>Nové heslo</button></form></td></tr>",
            role_select("role", u.role),
            toggle.0,
            toggle.1
        );
    }
    b += "</table><h3>Nový uživatel</h3><form method=\"post\" action=\"/uzivatele\">\
          <p><label>Jméno<br><input name=\"name\" autocomplete=\"off\" required></label></p>\
          <p><label>Role<br>";
    b += &role_select("role", Role::Viewer);
    b += &format!(
        "</label></p><p><label>Heslo (aspoň {MIN_PASSWORD} znaků)<br><input name=\"password\" type=\"password\" autocomplete=\"new-password\" required></label></p>\
         <p><button>Vytvořit</button></p></form>\
         <p class=\"mut\">Role: správce = vše; sportovec = vlastní data a synchronizace; trenér = čtení a zápis do plánu; jen čtení = prohlížení.</p>"
    );
    auth.page("Uživatelé", b)
}

async fn users_page(State(auth): State<Arc<Ctx>>) -> Html<String> {
    users_view(&auth, None)
}

async fn user_create(State(auth): State<Arc<Ctx>>, Form(f): Form<BTreeMap<String, String>>) -> Response {
    let get = |k: &str| f.get(k).map(String::as_str).unwrap_or("");
    let res = Role::parse(get("role"))
        .ok_or_else(|| anyhow!("neznámá role"))
        .and_then(|r| auth.create_user(get("name").trim(), get("password"), r));
    match res {
        Ok(()) => users_view(&auth, Some((format!("Uživatel {} vytvořen.", get("name").trim()), true))).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, users_view(&auth, Some((format!("{e:#}"), false)))).into_response(),
    }
}

async fn user_action(
    State(auth): State<Arc<Ctx>>,
    UrlPath((name, action)): UrlPath<(String, String)>,
    Form(f): Form<BTreeMap<String, String>>,
) -> Response {
    let res: Result<String> = match action.as_str() {
        "role" => Role::parse(f.get("role").map(String::as_str).unwrap_or(""))
            .ok_or_else(|| anyhow!("neznámá role"))
            .and_then(|r| auth.update_user(&name, Some(r), None))
            .map(|_| format!("Role uživatele {name} uložena.")),
        "zablokovat" => auth.update_user(&name, None, Some(false)).map(|_| format!("Uživatel {name} zablokován a odhlášen.")),
        "odblokovat" => auth.update_user(&name, None, Some(true)).map(|_| format!("Uživatel {name} odblokován.")),
        "heslo" => auth
            .reset_password(&name)
            .map(|pw| format!("Nové heslo pro {name}: {pw} (ukazuje se jen teď, předej ho a nech změnit na stránce Účet).")),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    match res {
        Ok(m) => users_view(&auth, Some((m, true))).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, users_view(&auth, Some((format!("{e:#}"), false)))).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::TempDir;
    use tower::ServiceExt;

    #[test]
    fn role_a_opravneni() {
        assert!(Role::Admin.allows("users:manage"));
        assert!(Role::Athlete.allows("activities:write"));
        assert!(Role::Athlete.allows("jobs:run"));
        assert!(Role::Athlete.allows("modules:read"));
        assert!(!Role::Athlete.allows("modules:manage"));
        assert!(!Role::Athlete.allows("data:delete"));
        assert!(Role::Coach.allows("plan:write"));
        assert!(Role::Coach.allows("activities:read"));
        assert!(!Role::Coach.allows("activities:write"));
        assert!(!Role::Coach.allows("modules:read"));
        assert!(Role::Viewer.allows("health:read"));
        assert!(!Role::Viewer.allows("jobs:run"));
        assert!(!Role::Viewer.allows("plan:write"));
    }

    #[test]
    fn opravneni_podle_cesty() {
        let g = |p: &str| required_permission(&Method::GET, p);
        let po = |p: &str| required_permission(&Method::POST, p);
        assert_eq!(g("/").as_deref(), Some("activities:read"));
        assert_eq!(g("/moduly").as_deref(), Some("modules:read"));
        assert_eq!(po("/moduly").as_deref(), Some("modules:manage"));
        assert_eq!(po("/moduly/x/zapnout").as_deref(), Some("modules:manage"));
        assert_eq!(po("/sync").as_deref(), Some("jobs:run"));
        assert_eq!(po("/uzivatele/a/role").as_deref(), Some("users:manage"));
        assert_eq!(g("/m/sheet/import").as_deref(), Some("sheet:read"));
        assert_eq!(po("/m/sheet").as_deref(), Some("sheet:write"));
        assert_eq!(g("/ucet"), None);
        assert_eq!(po("/neco").as_deref(), Some("data:write"));
    }

    #[test]
    fn uzivatele_hesla_a_zamek() {
        let dir = TempDir::new("auth-users");
        let a = Auth::open(&dir.0.join("auth")).unwrap();
        assert!(a.setup_code().is_some());
        assert!(a.setup_admin("spatny", "admin", "dlouhe-heslo-1").is_err());
        let code = a.setup_code().unwrap();
        a.setup_admin(&code, "admin", "dlouhe-heslo-1").unwrap();
        assert!(a.setup_code().is_none());
        assert!(a.create_user("Tomáš", "dlouhe-heslo-1", Role::Viewer).is_err(), "diakritika ve jméně");
        assert!(a.create_user("divak", "kratke", Role::Viewer).is_err(), "krátké heslo");
        a.create_user("divak", "dlouhe-heslo-2", Role::Viewer).unwrap();

        // heslo se neukládá v čitelné podobě
        let raw = std::fs::read_to_string(dir.0.join("auth/users.json")).unwrap();
        assert!(!raw.contains("dlouhe-heslo") && raw.contains("$argon2id$"));

        assert_eq!(a.login("divak", "spatne-heslo", "1.1.1.1"), Err(LoginError::Invalid));
        assert_eq!(a.login("nikdo", "spatne-heslo", "1.1.1.1"), Err(LoginError::Invalid));
        let t = a.login("divak", "dlouhe-heslo-2", "1.1.1.1").unwrap();
        assert_eq!(a.session(&t).unwrap().role, Role::Viewer);
        let raw = std::fs::read_to_string(dir.0.join("auth/sessions.json")).unwrap();
        assert!(!raw.contains(&t), "token relace se ukládá jen jako otisk");

        for _ in 0..MAX_FAILED {
            let _ = a.login("divak", "spatne-heslo", "2.2.2.2");
        }
        assert_eq!(a.login("divak", "dlouhe-heslo-2", "2.2.2.2"), Err(LoginError::Locked));

        // reset hesla zruší zámek i relace
        let pw = a.reset_password("divak").unwrap();
        assert!(a.session(&t).is_none());
        assert!(a.login("divak", &pw, "3.3.3.3").is_ok());

        // poslední správce se nedá zablokovat ani degradovat
        assert!(a.update_user("admin", None, Some(false)).is_err());
        assert!(a.update_user("admin", Some(Role::Viewer), None).is_err());
        a.update_user("divak", None, Some(false)).unwrap();
        assert_eq!(a.login("divak", &pw, "3.3.3.3"), Err(LoginError::Blocked));
    }

    #[test]
    fn limit_pokusu_z_jedne_adresy() {
        let dir = TempDir::new("auth-ip");
        let a = Auth::open(&dir.0.join("auth")).unwrap();
        for i in 0..IP_MAX_FAILED {
            let _ = a.login(&format!("nikdo{i}"), "x", "9.9.9.9");
        }
        assert_eq!(a.login("nikdo", "x", "9.9.9.9"), Err(LoginError::TooManyAttempts));
        assert_eq!(a.login("nikdo", "x", "8.8.8.8"), Err(LoginError::Invalid));
    }

    fn plain() -> PageFn {
        Arc::new(|t: &str, b: String| web::page(&[], t, b))
    }

    fn app(a: &Arc<Auth>) -> Router {
        let inner = Router::new()
            .route("/", get(|| async { Html(format!("prehled {}", current().map(|u| u.name).unwrap_or_default())) }))
            .route("/moduly/x/zapnout", post(|Form(f): Form<BTreeMap<String, String>>| async move { format!("ok {}", f.len()) }));
        protect(a.clone(), plain(), inner)
    }

    async fn send(app: &Router, method: &str, uri: &str, cookie: Option<&str>, form: Option<&str>) -> Response {
        let mut b = axum::http::Request::builder().method(method).uri(uri).header(header::ACCEPT, "text/html");
        if let Some(c) = cookie {
            b = b.header(header::COOKIE, format!("{COOKIE}={c}"));
        }
        let body = match form {
            Some(f) => {
                b = b.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
                Body::from(f.to_string())
            }
            None => Body::empty(),
        };
        app.clone().oneshot(b.body(body).unwrap()).await.unwrap()
    }

    async fn text(r: Response) -> String {
        String::from_utf8(to_bytes(r.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap()
    }

    #[tokio::test]
    async fn web_za_prihlasenim() {
        let dir = TempDir::new("auth-web");
        let a = Auth::open(&dir.0.join("auth")).unwrap();
        let app = app(&a);

        // bez uživatelů jen první spuštění
        let r = send(&app, "GET", "/", None, None).await;
        assert_eq!(r.headers()[header::LOCATION], "/prvni-spusteni");
        let code = a.setup_code().unwrap();
        let r = send(&app, "POST", "/prvni-spusteni", None, Some(&format!("code={code}&name=admin&password=dlouhe-heslo-1&password2=dlouhe-heslo-1"))).await;
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
        a.create_user("divak", "dlouhe-heslo-2", Role::Viewer).unwrap();

        // nepřihlášený → přihlášení s návratem
        let r = send(&app, "GET", "/", None, None).await;
        assert_eq!(r.headers()[header::LOCATION], "/login?next=%2F");
        let r = send(&app, "POST", "/moduly/x/zapnout", None, Some("a=1")).await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);

        // přihlášení nastaví bezpečnou cookie
        let r = send(&app, "POST", "/login", None, Some("name=admin&password=dlouhe-heslo-1&next=%2F")).await;
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
        let set = r.headers()[header::SET_COOKIE].to_str().unwrap().to_string();
        assert!(set.contains("HttpOnly") && set.contains("SameSite=Strict"));
        let token = set.split(';').next().unwrap().split_once('=').unwrap().1.to_string();
        assert!(text(send(&app, "GET", "/", Some(&token), None).await).await.contains("prehled admin"));

        // zápis bez CSRF tokenu odmítnut, s tokenem projde a handler pole csrf nevidí
        let r = send(&app, "POST", "/moduly/x/zapnout", Some(&token), Some("a=1")).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        let csrf = a.session(&token).unwrap().csrf;
        let r = send(&app, "POST", "/moduly/x/zapnout", Some(&token), Some(&format!("a=1&csrf={csrf}"))).await;
        assert_eq!(text(r).await, "ok 1");

        // divák nesmí spravovat moduly ani uživatele
        let t2 = a.login("divak", "dlouhe-heslo-2", "1.1.1.1").unwrap();
        let c2 = a.session(&t2).unwrap().csrf;
        let r = send(&app, "POST", "/moduly/x/zapnout", Some(&t2), Some(&format!("csrf={c2}"))).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        assert_eq!(send(&app, "GET", "/uzivatele", Some(&t2), None).await.status(), StatusCode::FORBIDDEN);
        assert_eq!(send(&app, "GET", "/uzivatele", Some(&token), None).await.status(), StatusCode::OK);

        // odhlášení zruší relaci; přesměrování jen v rámci aplikace
        let r = send(&app, "POST", "/odhlasit", Some(&token), Some(&format!("csrf={csrf}"))).await;
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
        assert!(a.session(&token).is_none());
        assert_eq!(safe_next(Some("//zly.example")), "/");
        assert_eq!(safe_next(Some("/joby")), "/joby");
    }

    #[tokio::test]
    async fn formulare_dostanou_csrf_token() {
        let dir = TempDir::new("auth-csrf");
        let a = Auth::open(&dir.0.join("auth")).unwrap();
        a.create_user("admin", "dlouhe-heslo-1", Role::Admin).unwrap();
        let t = a.login("admin", "dlouhe-heslo-1", "1.1.1.1").unwrap();
        let csrf = a.session(&t).unwrap().csrf;
        let app = protect(
            a.clone(),
            plain(),
            Router::new().route("/", get(|| async { web::page(&[], "x", "<form method=\"post\" action=\"/a\"><button>b</button></form>".into()) })),
        );
        let html = text(send(&app, "GET", "/", Some(&t), None).await).await;
        assert!(html.contains(&format!("name=\"csrf\" value=\"{csrf}\"")));
        assert!(html.contains("Odhlásit"));
    }
}
