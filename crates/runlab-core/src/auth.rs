//! Řízení přístupu (docs/BLUEPRINT.md kap. 6): uživatelé, role, relace, CSRF a první spuštění.
//!
//! Vše jde přes jednu vrstvu [`protect`]: přihlášení, oprávnění podle cesty, CSRF a limity pokusů.
//! Handlery jádra ani modulů přihlášení neřeší; aktuálního uživatele najdou přes [`current`].
//! Uživatelé a relace leží v `data/auth/` (JSON, práva jen pro vlastníka), hesla jako Argon2id,
//! z tokenu relace se ukládá jen otisk SHA-256.
use crate::{
    audit::{audit, AuditLog},
    web::{self, esc},
};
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
mod api;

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
        "/" | "/activities" | "/api/volume" | "/api/v1/prehled" => p("activities:read"),
        _ if path.starts_with("/api/v1/aktivity") => p(if read { "activities:read" } else { "activities:write" }),
        _ if path.starts_with("/api/v1/kalendar") || path.starts_with("/api/v1/plan") || path.starts_with("/api/v1/zavody") => p(if read { "plan:read" } else { "plan:write" }),
        _ if path.starts_with("/api/ingest/") => Some(format!("ingest:{}", &path["/api/ingest/".len()..])),
        "/odhlasit" => None,
        _ if path == "/ucet" || path.starts_with("/ucet/") || path == "/api/v1/ucet" || path.starts_with("/api/v1/ucet/") => None,
        _ if path.starts_with("/api/v1/uzivatele") || path == "/api/v1/audit" => p("users:manage"),
        _ if path.starts_with("/api/v1/tokeny") => p("tokens:manage"),
        _ if path.starts_with("/api/v1/moduly") => p(if read { "modules:read" } else { "modules:manage" }),
        _ if path.starts_with("/api/v1/joby") => p(if read { "jobs:read" } else { "jobs:run" }),
        "/moduly" if read => p("modules:read"),
        "/joby" if read => p("jobs:read"),
        "/sync" => p("jobs:run"),
        _ if path.starts_with("/moduly") => p("modules:manage"),
        _ if path.starts_with("/joby/") => p("jobs:run"),
        _ if path.starts_with("/uzivatele") || path == "/audit" => p("users:manage"),
        _ if path.starts_with("/tokeny") => p("tokens:manage"),
        _ if path.starts_with("/aktivity") => p(if read { "activities:read" } else { "activities:write" }),
        _ if path == "/plan" || path.starts_with("/plan/") || path.starts_with("/zavody") || path.starts_with("/kalendar") => {
            p(if read { "plan:read" } else { "plan:write" })
        }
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
    /// Přístup API tokenem: jeho rozsah oprávnění a název (relace z prohlížeče = `None`).
    pub token: Option<(String, Vec<String>)>,
    pub ip: String,
    pub(crate) audit: Option<Arc<AuditLog>>,
}

impl CurrentUser {
    fn new(name: String, role: Role, csrf: String) -> Self {
        CurrentUser { name, role, csrf, token: None, ip: String::new(), audit: None }
    }

    /// Oprávnění: role uživatele, u tokenu navíc jeho rozsah.
    pub fn allows(&self, perm: &str) -> bool {
        self.role.allows(perm) && self.token.as_ref().is_none_or(|(_, scope)| scope.iter().any(|s| scope_match(s, perm)))
    }

    /// Kdo to udělal, pro audit (u tokenu i jeho název).
    pub fn actor(&self) -> String {
        match &self.token {
            Some((t, _)) => format!("{} (token {t})", self.name),
            None => self.name.clone(),
        }
    }
}

/// Položka rozsahu tokenu: `oblast:akce`, `oblast:*` nebo `*`.
fn scope_match(pattern: &str, perm: &str) -> bool {
    pattern == "*" || pattern == perm || pattern.strip_suffix('*').is_some_and(|pre| pre.ends_with(':') && perm.starts_with(pre))
}

fn check_scope(scope: &[String]) -> Result<()> {
    if scope.is_empty() {
        bail!("token musí mít aspoň jedno oprávnění");
    }
    for s in scope {
        let ok = s == "*"
            || s.split_once(':').is_some_and(|(a, b)| {
                !a.is_empty()
                    && a.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                    && (b == "*" || (!b.is_empty() && b.chars().all(|c| c.is_ascii_lowercase() || c == '-' || c == '_')))
            });
        if !ok {
            bail!("neplatné oprávnění „{s}“ (tvar oblast:akce, oblast:* nebo *)");
        }
    }
    Ok(())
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
    current().is_none_or(|u| u.allows(perm))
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
    /// Tajemství TOTP (base32), je-li druhý faktor zapnutý.
    #[serde(default)]
    totp: Option<String>,
    /// Tajemství čekající na potvrzení prvním kódem.
    #[serde(default)]
    totp_pending: Option<String>,
    /// Poslední použitý krok TOTP (kód nejde použít dvakrát).
    #[serde(default)]
    totp_last: u64,
    /// Otisky nepoužitých záložních kódů.
    #[serde(default)]
    backup: Vec<String>,
}

impl User {
    pub fn locked(&self) -> bool {
        self.locked_until > now()
    }

    pub fn has_totp(&self) -> bool {
        self.totp.is_some()
    }

    pub fn backup_left(&self) -> usize {
        self.backup.len()
    }
}

/// API token pro stroje (n8n, skripty). Uloží se jen otisk hodnoty.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApiToken {
    pub id: String,
    pub name: String,
    /// Uživatel, který token vytvořil; token nikdy nesmí víc než jeho role.
    pub owner: String,
    pub scope: Vec<String>,
    hash: String,
    pub created: i64,
    pub expires: Option<i64>,
    #[serde(default)]
    pub last_used: i64,
}

pub const TOKEN_PREFIX: &str = "rl_";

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
    /// Heslo sedí, chybí druhý faktor; nese jednorázový lístek pro krok s kódem.
    SecondFactor(String),
}

/// Rozpracované přihlášení čekající na kód TOTP.
struct Ticket {
    user: String,
    expires: i64,
    attempts: u32,
}

const TICKET_SECS: i64 = 5 * 60;
const BACKUP_CODES: usize = 10;

pub struct Auth {
    users: JsonFile<Vec<User>>,
    sessions: JsonFile<HashMap<String, Session>>,
    setup_code: Mutex<Option<String>>,
    ip_failures: Mutex<HashMap<String, (u32, i64)>>,
    tickets: Mutex<HashMap<String, Ticket>>,
    tokens: JsonFile<Vec<ApiToken>>,
    audit: Arc<AuditLog>,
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
            tickets: Mutex::new(HashMap::new()),
            tokens: JsonFile::new(dir.join("tokens.json")),
            audit: AuditLog::new(dir.join("audit.jsonl")),
        }))
    }

    pub fn audit_log(&self) -> &AuditLog {
        &self.audit
    }

    /// Nový API token; vrátí (id, hodnota). Hodnota se ukáže jen jednou.
    pub fn create_token(&self, owner: &str, name: &str, scope: Vec<String>, days: Option<u32>) -> Result<(String, String)> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 {
            bail!("název tokenu: 1–64 znaků");
        }
        check_scope(&scope)?;
        if !self.users.load()?.iter().any(|u| u.name == owner && u.active) {
            bail!("neznámý nebo zablokovaný uživatel {owner}");
        }
        let value = format!("{TOKEN_PREFIX}{}", random_hex(24));
        let id = random_hex(4);
        let t = now();
        let tok = ApiToken {
            id: id.clone(),
            name: name.into(),
            owner: owner.into(),
            scope,
            hash: digest(&value),
            created: t,
            expires: days.filter(|d| *d > 0).map(|d| t + d as i64 * 86400),
            last_used: 0,
        };
        self.tokens.update(|v| {
            v.push(tok);
            Ok(())
        })?;
        Ok((id, value))
    }

    pub fn tokens(&self) -> Result<Vec<ApiToken>> {
        self.tokens.load()
    }

    pub fn revoke_token(&self, id: &str) -> Result<String> {
        self.tokens.update(|v| {
            let i = v.iter().position(|t| t.id == id).ok_or_else(|| anyhow!("neznámý token"))?;
            Ok(v.remove(i).name)
        })
    }

    /// Uživatel podle hodnoty tokenu (platný, vlastník aktivní).
    pub fn token_user(&self, value: &str) -> Option<CurrentUser> {
        if !value.starts_with(TOKEN_PREFIX) {
            return None;
        }
        let d = digest(value);
        let t = now();
        let tok = self.tokens.load().ok()?.into_iter().find(|x| constant_eq(&x.hash, &d))?;
        if tok.expires.is_some_and(|e| e <= t) {
            return None;
        }
        let owner = self.users.load().ok()?.into_iter().find(|u| u.name == tok.owner && u.active)?;
        if t - tok.last_used > 3600 {
            let _ = self.tokens.update(|v| {
                if let Some(x) = v.iter_mut().find(|x| x.id == tok.id) {
                    x.last_used = t;
                }
                Ok(())
            });
        }
        let mut u = CurrentUser::new(owner.name, owner.role, String::new());
        u.token = Some((tok.name, tok.scope));
        Some(u)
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
        self.audit.write(name, "", "spravce-vytvoren", "první spuštění");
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
            users.push(User {
                name: name.into(),
                password: hash,
                role,
                active: true,
                failed: 0,
                locked_until: 0,
                created: now(),
                totp: None,
                totp_pending: None,
                totp_last: 0,
                backup: vec![],
            });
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

    fn ip_blocked(&self, ip: &str, t: i64) -> bool {
        let mut f = self.ip_failures.lock().unwrap();
        f.retain(|_, (_, since)| t - *since < LOCK_SECS);
        f.get(ip).is_some_and(|(n, _)| *n >= IP_MAX_FAILED)
    }

    fn ip_failed(&self, ip: &str, t: i64) {
        self.ip_failures.lock().unwrap().entry(ip.to_string()).or_insert((0, t)).0 += 1;
    }

    /// Neúspěch u účtu: po `MAX_FAILED` pokusech dočasný zámek.
    fn user_failed(&self, name: &str, t: i64) {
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
    }

    fn new_session(&self, user: &str, t: i64) -> Result<String, LoginError> {
        let token = random_hex(32);
        let session = Session { user: user.to_string(), csrf: random_hex(16), created: t };
        self.sessions
            .update(|s| {
                s.retain(|_, v| t - v.created < SESSION_SECS);
                s.insert(digest(&token), session);
                Ok(())
            })
            .map_err(|_| LoginError::Invalid)?;
        Ok(token)
    }

    /// Přihlášení; při úspěchu vrátí token relace (do cookie, uloží se jen jeho otisk).
    /// Má-li účet druhý faktor, vrátí `LoginError::SecondFactor(lístek)` pro [`Auth::login_second`].
    pub fn login(&self, name: &str, password: &str, ip: &str) -> Result<String, LoginError> {
        let t = now();
        if self.ip_blocked(ip, t) {
            return Err(LoginError::TooManyAttempts);
        }
        let fail = |e: LoginError| {
            self.ip_failed(ip, t);
            self.audit.write(name, ip, "prihlaseni-neuspesne", &format!("{e:?}"));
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
            self.user_failed(name, t);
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
        if user.has_totp() {
            let ticket = random_hex(24);
            let mut tk = self.tickets.lock().unwrap();
            tk.retain(|_, v| v.expires > t);
            tk.insert(digest(&ticket), Ticket { user: user.name, expires: t + TICKET_SECS, attempts: 0 });
            return Err(LoginError::SecondFactor(ticket));
        }
        self.audit.write(&user.name, ip, "prihlaseni", "");
        self.new_session(&user.name, t)
    }

    /// Druhý krok přihlášení: kód z aplikace, nebo jednorázový záložní kód.
    pub fn login_second(&self, ticket: &str, code: &str, ip: &str) -> Result<String, LoginError> {
        let t = now();
        if self.ip_blocked(ip, t) {
            return Err(LoginError::TooManyAttempts);
        }
        let key = digest(ticket);
        let name = {
            let mut tk = self.tickets.lock().unwrap();
            tk.retain(|_, v| v.expires > t);
            match tk.get_mut(&key) {
                Some(v) if v.attempts < MAX_FAILED => {
                    v.attempts += 1;
                    v.user.clone()
                }
                _ => {
                    tk.remove(&key);
                    return Err(LoginError::Invalid);
                }
            }
        };
        let code = code.trim();
        let ok = self
            .users
            .update(|users| {
                let Some(u) = users.iter_mut().find(|u| u.name == name && u.active && !u.locked()) else { return Ok(false) };
                if let Some(step) = u.totp.as_deref().and_then(|s| crate::totp::verify(s, code, t, u.totp_last)) {
                    u.totp_last = step;
                    return Ok(true);
                }
                let d = digest(&code.replace(['-', ' '], "").to_ascii_lowercase());
                if let Some(i) = u.backup.iter().position(|b| constant_eq(b, &d)) {
                    u.backup.remove(i);
                    return Ok(true);
                }
                Ok(false)
            })
            .unwrap_or(false);
        if !ok {
            self.user_failed(&name, t);
            self.ip_failed(ip, t);
            self.audit.write(&name, ip, "prihlaseni-neuspesne", "špatný druhý faktor");
            return Err(LoginError::Invalid);
        }
        self.tickets.lock().unwrap().remove(&key);
        self.audit.write(&name, ip, "prihlaseni", "s druhým faktorem");
        self.new_session(&name, t)
    }

    fn update_pending_cancel(&self, name: &str) -> Result<()> {
        self.users.update(|users| {
            if let Some(u) = users.iter_mut().find(|u| u.name == name) {
                u.totp_pending = None;
            }
            Ok(())
        })
    }

    /// Začátek zapnutí druhého faktoru: nové tajemství čeká na potvrzení kódem.
    pub fn totp_begin(&self, name: &str) -> Result<String> {
        let secret = crate::totp::generate_secret();
        self.users.update(|users| {
            let u = users.iter_mut().find(|u| u.name == name).ok_or_else(|| anyhow!("neznámý uživatel"))?;
            u.totp_pending = Some(secret.clone());
            Ok(())
        })?;
        Ok(secret)
    }

    pub fn totp_pending(&self, name: &str) -> Option<String> {
        self.users.load().ok()?.into_iter().find(|u| u.name == name)?.totp_pending
    }

    /// Potvrzení prvním kódem: druhý faktor se zapne a vrátí se záložní kódy (ukázat jednou).
    pub fn totp_confirm(&self, name: &str, code: &str) -> Result<Vec<String>> {
        let codes: Vec<String> = (0..BACKUP_CODES).map(|_| random_readable(10).to_ascii_lowercase()).collect();
        let hashes: Vec<String> = codes.iter().map(|c| digest(c)).collect();
        self.users.update(|users| {
            let u = users.iter_mut().find(|u| u.name == name).ok_or_else(|| anyhow!("neznámý uživatel"))?;
            let pending = u.totp_pending.clone().ok_or_else(|| anyhow!("nejdřív zahaj zapnutí druhého faktoru"))?;
            let step = crate::totp::verify(&pending, code, now(), 0).ok_or_else(|| anyhow!("kód nesouhlasí, zkontroluj čas v telefonu"))?;
            u.totp = Some(pending);
            u.totp_pending = None;
            u.totp_last = step;
            u.backup = hashes;
            Ok(())
        })?;
        Ok(codes.iter().map(|c| format!("{}-{}", &c[..5], &c[5..])).collect())
    }

    /// Vypnutí druhého faktoru. Vlastní účet potvrzuje heslem, správce a příkaz v kontejneru bez něj.
    pub fn totp_disable(&self, name: &str, password: Option<&str>) -> Result<()> {
        self.users.update(|users| {
            let u = users.iter_mut().find(|u| u.name == name).ok_or_else(|| anyhow!("neznámý uživatel {name}"))?;
            if let Some(pw) = password {
                if !verify_password(pw, &u.password) {
                    bail!("heslo nesouhlasí");
                }
            }
            u.totp = None;
            u.totp_pending = None;
            u.totp_last = 0;
            u.backup.clear();
            Ok(())
        })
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
        Some(CurrentUser::new(u.name, u.role, s.csrf))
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

const PUBLIC: &[&str] = &["/login", "/login/kod", "/prvni-spusteni", "/health"];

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
        .route("/login/kod", post(login_code))
        .route("/prvni-spusteni", get(setup_page).post(setup_submit))
        .route("/odhlasit", post(logout))
        .route("/ucet", get(account_page).post(account_submit))
        .route("/ucet/2fa", post(account_2fa))
        .route("/uzivatele", get(users_page).post(user_create))
        .route("/uzivatele/{name}/{action}", post(user_action))
        .route("/tokeny", get(tokens_page).post(token_create))
        .route("/tokeny/{id}/zrusit", post(token_revoke))
        .route("/audit", get(audit_page))
        .with_state(cx.clone())
        .merge(api::router(cx.clone()));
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
    let bearer = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|v| v.trim().to_string());
    let user = match &bearer {
        Some(b) => auth.token_user(b),
        None => cookie(req.headers(), COOKIE).and_then(|t| auth.session(&t)),
    };
    let Some(mut user) = user else {
        if bearer.is_some() {
            return (StatusCode::UNAUTHORIZED, "neplatný nebo prošlý token").into_response();
        }
        return if wants_html(&req) {
            let target = req.uri().path_and_query().map(|p| p.as_str()).unwrap_or("/");
            let next: String = form_urlencoded::byte_serialize(target.as_bytes()).collect();
            Redirect::to(&format!("/login?next={next}")).into_response()
        } else {
            (StatusCode::UNAUTHORIZED, "nepřihlášeno").into_response()
        };
    };
    user.ip = client_ip(&req);
    user.audit = Some(auth.audit.clone());
    if let Some(p) = required_permission(req.method(), &path) {
        if !user.allows(&p) {
            return if user.token.is_some() {
                (StatusCode::FORBIDDEN, format!("token nemá oprávnění {p}")).into_response()
            } else {
                forbidden(&format!("Role {} nemá oprávnění {p}.", user.role.label()))
            };
        }
    }
    // token neposílá cookie, CSRF se u něj nekontroluje
    let req = if user.token.is_some() || matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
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
    let res = auth.login(get("name").trim(), get("password"), &ip);
    login_result(res, &next, secure, false).await
}

/// Druhý krok: kód z aplikace k lístku z prvního kroku.
async fn login_code(State(auth): State<Arc<Ctx>>, req: Request) -> Response {
    let ip = client_ip(&req);
    let secure = https(req.headers());
    let Ok(Form(f)) = Form::<BTreeMap<String, String>>::from_request_ext(req).await else {
        return (StatusCode::BAD_REQUEST, "chybný formulář").into_response();
    };
    let get = |k: &str| f.get(k).map(String::as_str).unwrap_or("");
    let next = safe_next(f.get("next").map(String::as_str));
    let res = auth.login_second(get("ticket"), get("code"), &ip);
    login_result(res, &next, secure, true).await
}

async fn login_result(res: Result<String, LoginError>, next: &str, secure: bool, second: bool) -> Response {
    match res {
        Ok(token) => {
            let mut r = Redirect::to(next).into_response();
            r.headers_mut().insert(header::SET_COOKIE, session_cookie(&token, SESSION_SECS, secure));
            r
        }
        Err(LoginError::SecondFactor(ticket)) => code_form(&ticket, next, None).into_response(),
        Err(e) => {
            // zpomalení každého neúspěchu
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let msg = match e {
                LoginError::Invalid if second => "Kód nesouhlasí nebo přihlášení vypršelo. Přihlas se znovu.",
                LoginError::Invalid => "Špatné jméno nebo heslo.",
                LoginError::Locked => "Účet je po opakovaných pokusech dočasně zablokovaný, zkus to za 15 minut.",
                LoginError::Blocked => "Účet je zablokovaný.",
                LoginError::TooManyAttempts => "Příliš mnoho neúspěšných pokusů, zkus to za 15 minut.",
                LoginError::SecondFactor(_) => unreachable!(),
            };
            (StatusCode::UNAUTHORIZED, login_form(next, Some(msg))).into_response()
        }
    }
}

fn code_form(ticket: &str, next: &str, msg: Option<&str>) -> Html<String> {
    let msg = msg.map(|m| format!("<p class=\"err\">{}</p>", esc(m))).unwrap_or_default();
    auth_page(
        "Ověřovací kód",
        format!(
            "<h2>Ověřovací kód</h2>{msg}<form method=\"post\" action=\"/login/kod\">\
             <input type=\"hidden\" name=\"ticket\" value=\"{}\"><input type=\"hidden\" name=\"next\" value=\"{}\">\
             <p><label>Kód z aplikace (6 číslic) nebo záložní kód<br>\
             <input name=\"code\" autocomplete=\"one-time-code\" inputmode=\"numeric\" autofocus required></label></p>\
             <p><button>Ověřit</button></p></form>",
            esc(ticket),
            esc(next)
        ),
    )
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
    audit("odhlaseni", "");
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
    account_view_with(cx, msg, "")
}

/// Sekce druhého faktoru na stránce Účet.
fn twofa_section(cx: &Ctx, name: &str) -> String {
    let user = cx.users().unwrap_or_default().into_iter().find(|u| u.name == name);
    let Some(user) = user else { return String::new() };
    let mut b = String::from("<h3>Druhý faktor (TOTP)</h3>");
    if user.has_totp() {
        b += &format!(
            "<p class=\"ok\">Zapnutý. Zbývá {} záložních kódů.</p>\
             <form method=\"post\" action=\"/ucet/2fa\"><input type=\"hidden\" name=\"action\" value=\"off\">\
             <p><label>Heslo pro vypnutí<br><input name=\"password\" type=\"password\" autocomplete=\"current-password\" required></label></p>\
             <p><button>Vypnout druhý faktor</button></p></form>",
            user.backup_left()
        );
    } else if let Some(secret) = user.totp_pending.as_deref() {
        let uri = crate::totp::otpauth_uri("runlab", name, secret);
        b += &format!(
            "<p>Naskenuj QR kód v aplikaci (Aegis, Google Authenticator, 1Password, Bitwarden…) a opiš kód, který ukáže.</p>\
             <div style=\"max-width:220px\">{}</div><p class=\"mut\">Ruční zadání: <code>{}</code></p>\
             <form method=\"post\" action=\"/ucet/2fa\"><input type=\"hidden\" name=\"action\" value=\"confirm\">\
             <p><label>Kód z aplikace<br><input name=\"code\" autocomplete=\"one-time-code\" inputmode=\"numeric\" required></label></p>\
             <p><button>Zapnout</button></p></form>\
             <form method=\"post\" action=\"/ucet/2fa\"><input type=\"hidden\" name=\"action\" value=\"cancel\"><button>Zrušit</button></form>",
            crate::totp::qr_svg(&uri),
            esc(secret)
        );
    } else {
        b += "<p class=\"mut\">Vypnutý. Po zapnutí bude přihlášení chtít i kód z aplikace v telefonu.</p>\
              <form method=\"post\" action=\"/ucet/2fa\"><input type=\"hidden\" name=\"action\" value=\"start\"><button>Zapnout druhý faktor</button></form>";
    }
    b
}

fn account_view_with(cx: &Ctx, msg: Option<(&str, bool)>, extra: &str) -> Html<String> {
    let u = current().map(|u| (u.name, u.role.label())).unwrap_or_default();
    let msg = msg.map(|(m, ok)| format!("<p class=\"{}\">{}</p>", if ok { "ok" } else { "err" }, esc(m))).unwrap_or_default();
    let twofa = twofa_section(cx, &u.0);
    cx.page(
        "Účet",
        format!(
            "<h2>Účet</h2><p>Přihlášen jako <b>{}</b> ({})</p>{msg}<h3>Změna hesla</h3>\
             <form method=\"post\" action=\"/ucet\">\
             <p><label>Současné heslo<br><input name=\"old\" type=\"password\" autocomplete=\"current-password\" required></label></p>\
             <p><label>Nové heslo (aspoň {MIN_PASSWORD} znaků)<br><input name=\"new\" type=\"password\" autocomplete=\"new-password\" required></label></p>\
             <p><label>Nové heslo znovu<br><input name=\"new2\" type=\"password\" autocomplete=\"new-password\" required></label></p>\
             <p><button>Změnit heslo</button></p></form>\
             <p class=\"mut\">Po změně hesla se odhlásí všechna zařízení.</p>{twofa}",
            esc(&u.0),
            u.1
        ) + extra,
    )
}

async fn account_2fa(State(auth): State<Arc<Ctx>>, Form(f): Form<BTreeMap<String, String>>) -> Response {
    let Some(u) = current() else { return Redirect::to("/login").into_response() };
    if u.token.is_some() {
        return (StatusCode::FORBIDDEN, "účet jde měnit jen po přihlášení, ne API tokenem").into_response();
    }
    let get = |k: &str| f.get(k).map(String::as_str).unwrap_or("");
    let res: Result<(String, String)> = match get("action") {
        "start" => auth.totp_begin(&u.name).map(|_| (String::new(), String::new())),
        "cancel" => auth.update_pending_cancel(&u.name).map(|_| ("Zapnutí zrušeno.".into(), String::new())),
        "confirm" => auth.totp_confirm(&u.name, get("code")).map(|codes| {
            audit("2fa-zapnuto", "");
            let list: String = codes.iter().map(|c| format!("<li><code>{c}</code></li>")).collect();
            (
                "Druhý faktor je zapnutý.".into(),
                format!(
                    "<h3>Záložní kódy</h3><p>Ulož si je (každý platí jednou, když nemáš telefon). Ukazují se jen teď.</p><ul>{list}</ul>"
                ),
            )
        }),
        "off" => auth.totp_disable(&u.name, Some(get("password"))).map(|_| {
            audit("2fa-vypnuto", "vlastní");
            ("Druhý faktor je vypnutý.".into(), String::new())
        }),
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    match res {
        Ok((m, extra)) if m.is_empty() => account_view_with(&auth, None, &extra).into_response(),
        Ok((m, extra)) => account_view_with(&auth, Some((&m, true)), &extra).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, account_view(&auth, Some((&format!("{e:#}"), false)))).into_response(),
    }
}

async fn account_submit(State(auth): State<Arc<Ctx>>, Form(f): Form<BTreeMap<String, String>>) -> Response {
    let Some(u) = current() else { return Redirect::to("/login").into_response() };
    if u.token.is_some() {
        return (StatusCode::FORBIDDEN, "účet jde měnit jen po přihlášení, ne API tokenem").into_response();
    }
    let get = |k: &str| f.get(k).map(String::as_str).unwrap_or("");
    let res = if get("new") != get("new2") {
        Err(anyhow!("nová hesla se neshodují"))
    } else {
        auth.change_own_password(&u.name, get("old"), get("new"))
    };
    match res {
        Ok(()) => {
            audit("heslo-zmeneno", "vlastní");
            Redirect::to("/login").into_response()
        }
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
    b += "<table><tr><th class=\"l\">Jméno</th><th class=\"l\">Role</th><th class=\"l\">Stav</th><th class=\"l\">2FA</th><th></th></tr>";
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
             <td class=\"l\">{state}</td><td class=\"l\">{}</td><td>\
             <form method=\"post\" action=\"/uzivatele/{n}/{}\" style=\"display:inline\"><button>{}</button></form> \
             <form method=\"post\" action=\"/uzivatele/{n}/heslo\" style=\"display:inline\"><button>Nové heslo</button></form>{}</td></tr>",
            role_select("role", u.role),
            if u.has_totp() { "zapnutý" } else { "–" },
            toggle.0,
            toggle.1,
            if u.has_totp() {
                format!(" <form method=\"post\" action=\"/uzivatele/{n}/2fa-vypnout\" style=\"display:inline\"><button>Vypnout 2FA</button></form>")
            } else {
                String::new()
            }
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
        Ok(()) => {
            audit("uzivatel-vytvoren", &format!("{} ({})", get("name").trim(), get("role")));
            users_view(&auth, Some((format!("Uživatel {} vytvořen.", get("name").trim()), true))).into_response()
        }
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
        "2fa-vypnout" => auth.totp_disable(&name, None).map(|_| format!("Druhý faktor uživatele {name} vypnut.")),
        "heslo" => auth
            .reset_password(&name)
            .map(|pw| format!("Nové heslo pro {name}: {pw} (ukazuje se jen teď, předej ho a nech změnit na stránce Účet).")),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    match res {
        Ok(m) => {
            let detail = match action.as_str() {
                "role" => format!("{name} → {}", f.get("role").map(String::as_str).unwrap_or("")),
                _ => name.clone(),
            };
            audit(&format!("uzivatel-{action}"), &detail);
            users_view(&auth, Some((m, true))).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, users_view(&auth, Some((format!("{e:#}"), false)))).into_response(),
    }
}

fn fmt_ts(ts: i64) -> String {
    use chrono::TimeZone;
    if ts <= 0 {
        return "–".into();
    }
    chrono::Local.timestamp_opt(ts, 0).single().map(|d| d.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

fn tokens_view(cx: &Ctx, msg: Option<(String, bool)>, created: Option<&str>) -> Html<String> {
    let mut b = String::from("<h2>API tokeny</h2><p class=\"mut\">Pro stroje (n8n, skripty): hlavička <code>Authorization: Bearer &lt;token&gt;</code>. \
         Token nesmí víc než role uživatele, který ho vytvořil, a jen v rozsahu svých oprávnění.</p>");
    if let Some((m, ok)) = msg {
        b += &format!("<p class=\"{}\">{}</p>", if ok { "ok" } else { "err" }, esc(&m));
    }
    if let Some(v) = created {
        b += &format!(
            "<p><b>Hodnota tokenu (ukazuje se jen teď, ulož ji třeba do credentialu v n8n):</b><br><code>{}</code></p>",
            esc(v)
        );
    }
    let tokens = cx.tokens().unwrap_or_default();
    if tokens.is_empty() {
        b += "<p class=\"mut\">Žádné tokeny.</p>";
    } else {
        b += "<table><tr><th class=\"l\">Název</th><th class=\"l\">Vlastník</th><th class=\"l\">Oprávnění</th><th>Vytvořen</th><th>Platí do</th><th>Naposledy</th><th></th></tr>";
        for t in tokens {
            b += &format!(
                "<tr><td class=\"l\">{}</td><td class=\"l\">{}</td><td class=\"l\">{}</td><td>{}</td><td>{}</td><td>{}</td>\
                 <td><form method=\"post\" action=\"/tokeny/{}/zrusit\"><button>Zrušit</button></form></td></tr>",
                esc(&t.name),
                esc(&t.owner),
                esc(&t.scope.join(", ")),
                fmt_ts(t.created),
                t.expires.map(fmt_ts).unwrap_or_else(|| "bez omezení".into()),
                fmt_ts(t.last_used),
                esc(&t.id)
            );
        }
        b += "</table>";
    }
    b += "<h3>Nový token</h3><form method=\"post\" action=\"/tokeny\">\
          <p><label>Název<br><input name=\"name\" placeholder=\"n8n plán do hodinek\" required></label></p>\
          <p><label>Oprávnění (oddělená čárkou)<br><input name=\"scope\" value=\"activities:read\" size=\"50\" required></label><br>\
          <span class=\"mut\">např. activities:read, health:read, plan:read, plan:write, jobs:run, sheet:write; oblast:* = vše v oblasti</span></p>\
          <p><label>Platnost (dní, 0 = bez omezení)<br><input name=\"days\" type=\"number\" min=\"0\" value=\"365\"></label></p>\
          <p><button>Vytvořit</button></p></form>";
    cx.page("API tokeny", b)
}

async fn tokens_page(State(auth): State<Arc<Ctx>>) -> Html<String> {
    tokens_view(&auth, None, None)
}

async fn token_create(State(auth): State<Arc<Ctx>>, Form(f): Form<BTreeMap<String, String>>) -> Response {
    let Some(u) = current() else { return Redirect::to("/login").into_response() };
    let get = |k: &str| f.get(k).map(String::as_str).unwrap_or("");
    let scope: Vec<String> = get("scope").split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    let days = get("days").trim().parse::<u32>().ok();
    match auth.create_token(&u.name, get("name"), scope.clone(), days) {
        Ok((_, value)) => {
            audit("token-vytvoren", &format!("{} [{}]", get("name").trim(), scope.join(", ")));
            tokens_view(&auth, Some(("Token vytvořen.".into(), true)), Some(&value)).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, tokens_view(&auth, Some((format!("{e:#}"), false)), None)).into_response(),
    }
}

async fn token_revoke(State(auth): State<Arc<Ctx>>, UrlPath(id): UrlPath<String>) -> Response {
    match auth.revoke_token(&id) {
        Ok(name) => {
            audit("token-zrusen", &name);
            tokens_view(&auth, Some((format!("Token {name} zrušen."), true)), None).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, tokens_view(&auth, Some((format!("{e:#}"), false)), None)).into_response(),
    }
}

async fn audit_page(State(auth): State<Arc<Ctx>>) -> Html<String> {
    let mut b = String::from(
        "<h2>Audit</h2><p class=\"mut\">Posledních 300 událostí: přihlášení, změny účtů, tokenů a modulů, ruční spuštění.</p>\
         <table><tr><th class=\"l\">Kdy</th><th class=\"l\">Kdo</th><th class=\"l\">Odkud</th><th class=\"l\">Akce</th><th class=\"l\">Detail</th></tr>",
    );
    for e in auth.audit_log().recent(300) {
        b += &format!(
            "<tr><td class=\"l\">{}</td><td class=\"l\">{}</td><td class=\"l\">{}</td><td class=\"l\">{}</td><td class=\"l\">{}</td></tr>",
            fmt_ts(e.ts),
            esc(&e.user),
            esc(&e.ip),
            esc(&e.action),
            esc(&e.detail)
        );
    }
    auth.page("Audit", b + "</table>")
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
        assert_eq!(g("/aktivity/nova").as_deref(), Some("activities:read"));
        assert_eq!(po("/aktivity/x/smazat").as_deref(), Some("activities:write"));
        assert_eq!(g("/plan").as_deref(), Some("plan:read"));
        assert_eq!(po("/plan/manual:1").as_deref(), Some("plan:write"));
        assert_eq!(po("/zavody").as_deref(), Some("plan:write"));
        assert_eq!(g("/kalendar").as_deref(), Some("plan:read"));
        assert_eq!(po("/api/ingest/plan_entries").as_deref(), Some("ingest:plan_entries"));
        assert!(check_scope(&["ingest:plan_entries".into()]).is_ok(), "akce s podtržítkem (název tabulky)");
        assert!(Role::Athlete.allows("ingest:plan_entries") && !Role::Coach.allows("ingest:plan_entries"));
        assert_eq!(po("/kalendar/blokace").as_deref(), Some("plan:write"));
        assert_eq!(g("/api/v1/kalendar").as_deref(), Some("plan:read"));
        assert_eq!(po("/api/v1/plan").as_deref(), Some("plan:write"));
        assert_eq!(g("/api/v1/zavody").as_deref(), Some("plan:read"));
        assert_eq!(po("/api/v1/aktivity").as_deref(), Some("activities:write"));
        assert_eq!(g("/api/v1/aktivity/x").as_deref(), Some("activities:read"));
        assert_eq!(g("/api/v1/moduly").as_deref(), Some("modules:read"));
        assert_eq!(g("/api/v1/ucet").as_deref(), None);
        assert_eq!(po("/api/v1/ucet/heslo").as_deref(), None);
        assert_eq!(g("/api/v1/uzivatele").as_deref(), Some("users:manage"));
        assert_eq!(po("/api/v1/uzivatele/x/heslo").as_deref(), Some("users:manage"));
        assert_eq!(g("/api/v1/audit").as_deref(), Some("users:manage"));
        assert_eq!(g("/api/v1/tokeny").as_deref(), Some("tokens:manage"));
        assert_eq!(po("/api/v1/moduly/sheet/zapnout").as_deref(), Some("modules:manage"));
        assert_eq!(g("/api/v1/joby").as_deref(), Some("jobs:read"));
        assert_eq!(po("/api/v1/joby/garmin-bridge/sync").as_deref(), Some("jobs:run"));
        assert_eq!(po("/api/v1/zavody").as_deref(), Some("plan:write"));
        assert_eq!(required_permission(&Method::DELETE, "/api/v1/kalendar/blokace/x").as_deref(), Some("plan:write"));
        assert_eq!(g("/planovac").as_deref(), None, "jen /plan a /plan/…");
        // trenérka smí plán, ne aktivity; divák jen číst
        assert!(Role::Coach.allows("plan:write") && !Role::Coach.allows("activities:write"));
        assert!(Role::Viewer.allows("plan:read") && !Role::Viewer.allows("plan:write"));
        assert!(Role::Athlete.allows("activities:write"));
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
    fn druhy_faktor() {
        let dir = TempDir::new("auth-2fa");
        let a = Auth::open(&dir.0.join("auth")).unwrap();
        a.create_user("tomas", "dlouhe-heslo-1", Role::Admin).unwrap();
        let secret = a.totp_begin("tomas").unwrap();
        assert!(a.totp_confirm("tomas", "abcdef").is_err());
        let code = crate::totp::code_for(&secret, now()).unwrap();
        let backups = a.totp_confirm("tomas", &code).unwrap();
        assert_eq!(backups.len(), BACKUP_CODES);
        let raw = std::fs::read_to_string(dir.0.join("auth/users.json")).unwrap();
        assert!(!raw.contains(&backups[0]), "záložní kódy jen jako otisk");

        // heslo samo nestačí; stejný kód podruhé neprojde
        let Err(LoginError::SecondFactor(t1)) = a.login("tomas", "dlouhe-heslo-1", "1.1.1.1") else { panic!("chci druhý faktor") };
        assert_eq!(a.login_second(&t1, &code, "1.1.1.1"), Err(LoginError::Invalid));
        let next = crate::totp::code_for(&secret, now() + 30).unwrap();
        assert!(a.login_second(&t1, &next, "1.1.1.1").is_ok());
        assert_eq!(a.login_second(&t1, &next, "1.1.1.1"), Err(LoginError::Invalid), "lístek je jednorázový");

        // záložní kód platí jednou (i s pomlčkou a velkými písmeny)
        let Err(LoginError::SecondFactor(t2)) = a.login("tomas", "dlouhe-heslo-1", "1.1.1.1") else { panic!() };
        assert!(a.login_second(&t2, &backups[0].to_uppercase(), "1.1.1.1").is_ok());
        let Err(LoginError::SecondFactor(t3)) = a.login("tomas", "dlouhe-heslo-1", "1.1.1.1") else { panic!() };
        assert_eq!(a.login_second(&t3, &backups[0], "1.1.1.1"), Err(LoginError::Invalid));

        // po MAX_FAILED špatných kódech lístek propadne
        for _ in 1..MAX_FAILED {
            let _ = a.login_second(&t3, "000000", "1.1.1.1");
        }
        assert_eq!(a.login_second(&t3, &backups[1], "1.1.1.1"), Err(LoginError::Invalid));
        // špatné kódy se počítají do zámku účtu (hádání kódu)
        assert_eq!(a.login("tomas", "dlouhe-heslo-1", "1.1.1.1"), Err(LoginError::Locked));
        a.update_user("tomas", None, Some(true)).unwrap(); // správce odemkne

        // vypnutí chce heslo
        assert!(a.totp_disable("tomas", Some("spatne")).is_err());
        a.totp_disable("tomas", Some("dlouhe-heslo-1")).unwrap();
        assert!(a.login("tomas", "dlouhe-heslo-1", "1.1.1.1").is_ok());
    }

    #[tokio::test]
    async fn prihlaseni_s_kodem_pres_web() {
        let dir = TempDir::new("auth-2fa-web");
        let a = Auth::open(&dir.0.join("auth")).unwrap();
        a.create_user("tomas", "dlouhe-heslo-1", Role::Admin).unwrap();
        let secret = a.totp_begin("tomas").unwrap();
        a.totp_confirm("tomas", &crate::totp::code_for(&secret, now()).unwrap()).unwrap();
        let app = app(&a);
        let r = send(&app, "POST", "/login", None, Some("name=tomas&password=dlouhe-heslo-1&next=%2F")).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert!(r.headers().get(header::SET_COOKIE).is_none(), "bez kódu žádná relace");
        let html = text(r).await;
        let ticket = html.split("name=\"ticket\" value=\"").nth(1).unwrap().split('"').next().unwrap().to_string();
        let code = crate::totp::code_for(&secret, now() + 30).unwrap();
        let r = send(&app, "POST", "/login/kod", None, Some(&format!("ticket={ticket}&code={code}&next=%2F"))).await;
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
        assert!(r.headers()[header::SET_COOKIE].to_str().unwrap().contains(COOKIE));
    }

    #[test]
    fn rozsah_tokenu() {
        assert!(scope_match("*", "activities:read"));
        assert!(scope_match("activities:*", "activities:read"));
        assert!(!scope_match("activities:*", "activitiesx:read"));
        assert!(scope_match("plan:write", "plan:write"));
        assert!(!scope_match("plan:read", "plan:write"));
        assert!(check_scope(&["activities:read".into(), "sheet:*".into()]).is_ok());
        assert!(check_scope(&[]).is_err());
        assert!(check_scope(&["Activities:read".into()]).is_err());
        assert!(check_scope(&["activities".into()]).is_err());
    }

    #[tokio::test]
    async fn api_token() {
        let dir = TempDir::new("auth-token");
        let a = Auth::open(&dir.0.join("auth")).unwrap();
        a.create_user("tomas", "dlouhe-heslo-1", Role::Admin).unwrap();
        a.create_user("radka", "dlouhe-heslo-2", Role::Coach).unwrap();
        let (_, value) = a.create_token("tomas", "n8n", vec!["activities:read".into(), "jobs:run".into()], Some(30)).unwrap();
        let (coach_id, coach_tok) = a.create_token("radka", "skript", vec!["*".into()], None).unwrap();
        assert!(value.starts_with(TOKEN_PREFIX));
        let raw = std::fs::read_to_string(dir.0.join("auth/tokens.json")).unwrap();
        assert!(!raw.contains(&value), "hodnota tokenu se neukládá");

        let app = app(&a);
        let bearer = |v: &str| format!("Bearer {v}");
        let call = |method: &'static str, uri: &'static str, tok: String| {
            let app = app.clone();
            async move {
                let req = axum::http::Request::builder().method(method).uri(uri).header(header::AUTHORIZATION, tok).body(Body::empty()).unwrap();
                app.oneshot(req).await.unwrap().status()
            }
        };
        assert_eq!(call("GET", "/activities", bearer(&value)).await, StatusCode::OK);
        assert_eq!(call("POST", "/sync", bearer(&value)).await, StatusCode::OK, "token bez CSRF");
        assert_eq!(call("GET", "/moduly", bearer(&value)).await, StatusCode::FORBIDDEN, "mimo rozsah tokenu");
        assert_eq!(call("GET", "/activities", bearer("rl_spatny")).await, StatusCode::UNAUTHORIZED);
        // token s * nesmí víc než role trenérky
        assert_eq!(call("GET", "/activities", bearer(&coach_tok)).await, StatusCode::OK);
        assert_eq!(call("POST", "/sync", bearer(&coach_tok)).await, StatusCode::FORBIDDEN);
        // zablokovaný vlastník = neplatný token; zrušený token taky
        a.update_user("radka", None, Some(false)).unwrap();
        assert_eq!(call("GET", "/activities", bearer(&coach_tok)).await, StatusCode::UNAUTHORIZED);
        a.update_user("radka", None, Some(true)).unwrap();
        a.revoke_token(&coach_id).unwrap();
        assert_eq!(call("GET", "/activities", bearer(&coach_tok)).await, StatusCode::UNAUTHORIZED);
        // audit zaznamenal ruční synchronizaci tokenem, bez hodnoty tokenu
        let log = std::fs::read_to_string(dir.0.join("auth/audit.jsonl")).unwrap_or_default();
        assert!(!log.contains(&value));
    }

    #[tokio::test]
    async fn api_spravy_a_ucet_tokenem() {
        let dir = TempDir::new("auth-api");
        let a = Auth::open(&dir.0.join("auth")).unwrap();
        a.create_user("tomas", "dlouhe-heslo-1", Role::Admin).unwrap();
        let (_, all) = a.create_token("tomas", "vse", vec!["*".into()], None).unwrap();
        let app = app(&a);
        let call = |method: &'static str, uri: &'static str, body: &'static str| {
            let app = app.clone();
            let tok = format!("Bearer {all}");
            async move {
                let req = axum::http::Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::AUTHORIZATION, tok)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body))
                    .unwrap();
                let r = app.oneshot(req).await.unwrap();
                (r.status(), text(r).await)
            }
        };
        // účet jen z prohlížeče, ani token s * nesmí měnit heslo nebo druhý faktor
        assert_eq!(call("GET", "/api/v1/ucet", "").await.0, StatusCode::FORBIDDEN);
        assert_eq!(call("POST", "/api/v1/ucet/heslo", r#"{"old":"dlouhe-heslo-1","new":"jine-heslo-123","new2":"jine-heslo-123"}"#).await.0, StatusCode::FORBIDDEN);
        assert_eq!(call("POST", "/api/v1/ucet/2fa", r#"{"action":"start"}"#).await.0, StatusCode::FORBIDDEN);
        let legacy = axum::http::Request::builder()
            .method("POST")
            .uri("/ucet/2fa")
            .header(header::AUTHORIZATION, format!("Bearer {all}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("action=start"))
            .unwrap();
        assert_eq!(app.clone().oneshot(legacy).await.unwrap().status(), StatusCode::FORBIDDEN, "ani stará stránka");
        assert!(a.users().unwrap()[0].totp_pending.is_none());

        // správa: seznamy bez hesel a hodnot tokenů
        let (st, users) = call("GET", "/api/v1/uzivatele", "").await;
        assert_eq!(st, StatusCode::OK);
        assert!(users.contains("\"tomas\"") && !users.contains("argon") && !users.contains("password\":\""));
        let (st, toks) = call("GET", "/api/v1/tokeny", "").await;
        assert_eq!(st, StatusCode::OK);
        assert!(toks.contains("\"vse\"") && !toks.contains(&all), "hodnota tokenu se nevrací");
        let (st, created) = call("POST", "/api/v1/tokeny", r#"{"name":"n8n","scope":["plan:read"],"days":30}"#).await;
        assert_eq!(st, StatusCode::CREATED);
        assert!(created.contains(TOKEN_PREFIX), "nová hodnota jen v odpovědi na vytvoření");
        assert_eq!(call("POST", "/api/v1/uzivatele", r#"{"name":"radka","role":"coach","password":"kratke"}"#).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(call("POST", "/api/v1/uzivatele", r#"{"name":"radka","role":"coach","password":"dlouhe-heslo-2"}"#).await.0, StatusCode::CREATED);
        let (st, reset) = call("POST", "/api/v1/uzivatele/radka/heslo", "").await;
        assert_eq!(st, StatusCode::OK, "{reset}");
        assert!(reset.contains("\"password\":\""));
        assert_eq!(call("POST", "/api/v1/uzivatele/radka/neco", "").await.0, StatusCode::NOT_FOUND);
        assert_eq!(call("GET", "/api/v1/audit", "").await.0, StatusCode::OK);
        let log = std::fs::read_to_string(dir.0.join("auth/audit.jsonl")).unwrap_or_default();
        assert!(log.contains("uzivatel-heslo") && !log.contains(&all));
    }

    #[test]
    fn prosly_token() {
        let dir = TempDir::new("auth-token-exp");
        let a = Auth::open(&dir.0.join("auth")).unwrap();
        a.create_user("tomas", "dlouhe-heslo-1", Role::Admin).unwrap();
        let (id, v) = a.create_token("tomas", "t", vec!["*".into()], Some(1)).unwrap();
        assert!(a.token_user(&v).is_some());
        a.tokens
            .update(|t| {
                t.iter_mut().find(|x| x.id == id).unwrap().expires = Some(now() - 1);
                Ok(())
            })
            .unwrap();
        assert!(a.token_user(&v).is_none());
    }

    #[test]
    fn audit_prihlaseni() {
        let dir = TempDir::new("auth-audit");
        let a = Auth::open(&dir.0.join("auth")).unwrap();
        a.create_user("tomas", "dlouhe-heslo-1", Role::Admin).unwrap();
        let _ = a.login("tomas", "spatne-heslo", "9.9.9.9");
        a.login("tomas", "dlouhe-heslo-1", "9.9.9.9").unwrap();
        let r = a.audit_log().recent(10);
        assert_eq!(r[0].action, "prihlaseni");
        assert_eq!(r[1].action, "prihlaseni-neuspesne");
        assert_eq!(r[1].ip, "9.9.9.9");
        let raw = std::fs::read_to_string(dir.0.join("auth/audit.jsonl")).unwrap();
        assert!(!raw.contains("spatne-heslo") && !raw.contains("dlouhe-heslo-1"), "hesla do auditu nepatří");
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
            .route("/moduly/x/zapnout", post(|Form(f): Form<BTreeMap<String, String>>| async move { format!("ok {}", f.len()) }))
            .route("/activities", get(|| async { "aktivity" }))
            .route("/sync", post(|| async { "sync" }));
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
