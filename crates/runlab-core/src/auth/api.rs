//! JSON API účtu a správy přístupu pro webovou aplikaci (#80): účet, uživatelé, tokeny, audit.
//!
//! Oprávnění hlídá [`super::required_permission`] stejně jako u starých stránek; účet jde měnit
//! jen z prohlížeče (relací), ne API tokenem. Hesla a hodnoty tokenů se vrací jen jednou, hned
//! po vytvoření, a nikdy se nelogují.
use super::{current, Ctx, Role, MIN_PASSWORD};
use crate::audit::audit;
use anyhow::anyhow;
use axum::{
    extract::{Path as UrlPath, State},
    http::StatusCode,
    response::{IntoResponse, Json, Response},
    routing::{get, post},
    Router,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) fn router(cx: Arc<Ctx>) -> Router {
    Router::new()
        .route("/api/v1/ucet", get(account))
        .route("/api/v1/ucet/heslo", post(password))
        .route("/api/v1/ucet/2fa", post(twofa))
        .route("/api/v1/uzivatele", get(users).post(user_create))
        .route("/api/v1/uzivatele/{name}/{action}", post(user_action))
        .route("/api/v1/tokeny", get(tokens).post(token_create))
        .route("/api/v1/tokeny/{id}", axum::routing::delete(token_revoke))
        .route("/api/v1/audit", get(audit_log))
        .with_state(cx)
}

fn bad(e: anyhow::Error) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": format!("{e:#}") }))).into_response()
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

#[derive(Serialize)]
struct RoleItem {
    id: &'static str,
    label: &'static str,
}

fn roles() -> Vec<RoleItem> {
    Role::ALL.iter().map(|r| RoleItem { id: r.as_str(), label: r.label() }).collect()
}

// ---------- účet ----------

#[derive(Serialize)]
struct Pending {
    secret: String,
    qr_svg: String,
}

#[derive(Serialize)]
struct Account {
    name: String,
    role: &'static str,
    role_label: &'static str,
    totp: bool,
    backup_left: usize,
    pending: Option<Pending>,
    min_password: usize,
    /// záložní kódy, jen v odpovědi na potvrzení druhého faktoru
    #[serde(skip_serializing_if = "Option::is_none")]
    backup_codes: Option<Vec<String>>,
}

/// Aktuální uživatel přihlášený relací; API token na účet nesmí.
fn session_user() -> Result<super::CurrentUser, Response> {
    match current() {
        Some(u) if u.token.is_none() => Ok(u),
        Some(_) => Err((StatusCode::FORBIDDEN, Json(json!({ "error": "účet jde měnit jen po přihlášení, ne API tokenem" }))).into_response()),
        None => Err(StatusCode::UNAUTHORIZED.into_response()),
    }
}

fn account_data(cx: &Ctx, name: &str, role: Role) -> Account {
    let user = cx.users().unwrap_or_default().into_iter().find(|u| u.name == name);
    let pending = user.as_ref().and_then(|u| u.totp_pending.clone()).map(|secret| {
        let uri = crate::totp::otpauth_uri("runlab", name, &secret);
        Pending { qr_svg: crate::totp::qr_svg(&uri), secret }
    });
    Account {
        name: name.to_string(),
        role: role.as_str(),
        role_label: role.label(),
        totp: user.as_ref().is_some_and(|u| u.has_totp()),
        backup_left: user.as_ref().map(|u| u.backup_left()).unwrap_or(0),
        pending,
        min_password: MIN_PASSWORD,
        backup_codes: None,
    }
}

async fn account(State(cx): State<Arc<Ctx>>) -> Response {
    match session_user() {
        Ok(u) => Json(account_data(&cx, &u.name, u.role)).into_response(),
        Err(r) => r,
    }
}

/// Změna vlastního hesla; po ní se odhlásí všechna zařízení (204, klient přejde na přihlášení).
async fn password(State(cx): State<Arc<Ctx>>, Json(v): Json<Value>) -> Response {
    let u = match session_user() {
        Ok(u) => u,
        Err(r) => return r,
    };
    let res = if s(&v, "new") != s(&v, "new2") {
        Err(anyhow!("nová hesla se neshodují"))
    } else {
        cx.change_own_password(&u.name, s(&v, "old"), s(&v, "new"))
    };
    match res {
        Ok(()) => {
            audit("heslo-zmeneno", "vlastní");
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => bad(e),
    }
}

/// Druhý faktor: `{"action": "start" | "cancel" | "confirm" (+code) | "off" (+password)}`.
async fn twofa(State(cx): State<Arc<Ctx>>, Json(v): Json<Value>) -> Response {
    let u = match session_user() {
        Ok(u) => u,
        Err(r) => return r,
    };
    let res = match s(&v, "action") {
        "start" => cx.totp_begin(&u.name).map(|_| None),
        "cancel" => cx.update_pending_cancel(&u.name).map(|_| None),
        "confirm" => cx.totp_confirm(&u.name, s(&v, "code")).map(|codes| {
            audit("2fa-zapnuto", "");
            Some(codes)
        }),
        "off" => cx.totp_disable(&u.name, Some(s(&v, "password"))).map(|_| {
            audit("2fa-vypnuto", "vlastní");
            None
        }),
        _ => Err(anyhow!("neznámá akce")),
    };
    match res {
        Ok(codes) => {
            let mut a = account_data(&cx, &u.name, u.role);
            a.backup_codes = codes;
            Json(a).into_response()
        }
        Err(e) => bad(e),
    }
}

// ---------- uživatelé ----------

#[derive(Serialize)]
struct UserItem {
    name: String,
    role: &'static str,
    role_label: &'static str,
    active: bool,
    locked: bool,
    totp: bool,
    me: bool,
}

#[derive(Serialize)]
struct Users {
    users: Vec<UserItem>,
    roles: Vec<RoleItem>,
    min_password: usize,
}

fn users_data(cx: &Ctx) -> anyhow::Result<Users> {
    let me = current().map(|u| u.name).unwrap_or_default();
    let users = cx
        .users()?
        .into_iter()
        .map(|u| UserItem {
            role: u.role.as_str(),
            role_label: u.role.label(),
            active: u.active,
            locked: u.locked(),
            totp: u.has_totp(),
            me: u.name == me,
            name: u.name,
        })
        .collect();
    Ok(Users { users, roles: roles(), min_password: MIN_PASSWORD })
}

async fn users(State(cx): State<Arc<Ctx>>) -> Response {
    match users_data(&cx) {
        Ok(u) => Json(u).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

async fn user_create(State(cx): State<Arc<Ctx>>, Json(v): Json<Value>) -> Response {
    let name = s(&v, "name").trim();
    let res = Role::parse(s(&v, "role")).ok_or_else(|| anyhow!("neznámá role")).and_then(|r| cx.create_user(name, s(&v, "password"), r));
    match res {
        Ok(()) => {
            audit("uzivatel-vytvoren", &format!("{name} ({})", s(&v, "role")));
            StatusCode::CREATED.into_response()
        }
        Err(e) => bad(e),
    }
}

/// Akce nad uživatelem: role (`{"role": …}`), zablokovat, odblokovat, 2fa-vypnout, heslo.
/// U `heslo` vrací nové heslo, jen jednou.
async fn user_action(State(cx): State<Arc<Ctx>>, UrlPath((name, action)): UrlPath<(String, String)>, body: axum::body::Bytes) -> Response {
    // akce bez parametrů smí mít prázdné tělo
    let v: Value = if body.iter().all(u8::is_ascii_whitespace) {
        Value::Null
    } else {
        match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(e) => return bad(anyhow!("tělo není JSON: {e}")),
        }
    };
    let res: anyhow::Result<(String, Option<String>)> = match action.as_str() {
        "role" => Role::parse(s(&v, "role"))
            .ok_or_else(|| anyhow!("neznámá role"))
            .and_then(|r| cx.update_user(&name, Some(r), None))
            .map(|_| (format!("Role uživatele {name} uložena."), None)),
        "zablokovat" => cx.update_user(&name, None, Some(false)).map(|_| (format!("Uživatel {name} zablokován a odhlášen."), None)),
        "odblokovat" => cx.update_user(&name, None, Some(true)).map(|_| (format!("Uživatel {name} odblokován."), None)),
        "2fa-vypnout" => cx.totp_disable(&name, None).map(|_| (format!("Druhý faktor uživatele {name} vypnut."), None)),
        "heslo" => cx.reset_password(&name).map(|pw| (format!("Nové heslo pro {name}."), Some(pw))),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    match res {
        Ok((message, pw)) => {
            let detail = if action == "role" { format!("{name} → {}", s(&v, "role")) } else { name.clone() };
            audit(&format!("uzivatel-{action}"), &detail);
            Json(json!({ "message": message, "password": pw })).into_response()
        }
        Err(e) => bad(e),
    }
}

// ---------- tokeny ----------

#[derive(Serialize)]
struct TokenItem {
    id: String,
    name: String,
    owner: String,
    scope: Vec<String>,
    created: i64,
    expires: Option<i64>,
    last_used: i64,
}

async fn tokens(State(cx): State<Arc<Ctx>>) -> Response {
    match cx.tokens() {
        Ok(t) => Json(json!({
            "tokens": t.into_iter().map(|t| TokenItem { id: t.id, name: t.name, owner: t.owner, scope: t.scope, created: t.created, expires: t.expires, last_used: t.last_used }).collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

/// Nový token: `{"name", "scope": ["plan:read", …] nebo "a, b", "days": 365}`; hodnotu vrací jen teď.
async fn token_create(State(cx): State<Arc<Ctx>>, Json(v): Json<Value>) -> Response {
    let Some(u) = current() else { return StatusCode::UNAUTHORIZED.into_response() };
    let scope: Vec<String> = match v.get("scope") {
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
        _ => s(&v, "scope").split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
    };
    let days = match v.get("days") {
        Some(Value::Number(n)) => n.as_u64().and_then(|d| u32::try_from(d).ok()),
        _ => s(&v, "days").trim().parse().ok(),
    };
    let name = s(&v, "name");
    match cx.create_token(&u.name, name, scope.clone(), days) {
        Ok((id, value)) => {
            audit("token-vytvoren", &format!("{} [{}]", name.trim(), scope.join(", ")));
            (StatusCode::CREATED, Json(json!({ "id": id, "value": value }))).into_response()
        }
        Err(e) => bad(e),
    }
}

async fn token_revoke(State(cx): State<Arc<Ctx>>, UrlPath(id): UrlPath<String>) -> Response {
    match cx.revoke_token(&id) {
        Ok(name) => {
            audit("token-zrusen", &name);
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => bad(e),
    }
}

// ---------- audit ----------

async fn audit_log(State(cx): State<Arc<Ctx>>) -> Response {
    Json(json!({ "events": cx.audit_log().recent(300) })).into_response()
}
