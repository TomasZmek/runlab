//! Ingest API (#18): `POST /api/ingest/{tabulka}` pro externí nástroje (n8n, skripty).
//!
//! Volá se s API tokenem s oprávněním `ingest:<tabulka>`. Tělo je JSON
//! `{"source": "…", "rows": [{…}, …]}`; řádky se ověří proti kanonickému schématu (neznámý sloupec,
//! špatný typ nebo chybějící klíč = 400 a nic se nezapíše) a uloží přes `store::upsert`.
//! `athlete_id` doplní jádro, `id` se složí ze `source` a `external_id`.
use crate::{
    audit::audit,
    runtime::Runtime,
    schema::{record_id, Kind, Table, DEFAULT_ATHLETE, SOURCE_MANUAL, TABLES},
};
use anyhow::{anyhow, bail, Result};
use axum::{
    extract::{Path as UrlPath, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use polars::prelude::*;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::sync::Arc;

/// Nejvíc řádků v jednom požadavku.
pub const MAX_ROWS: usize = 5000;
/// Tabulky, které přes ingest nejdou (provozní data jádra).
const BLOCKED: &[&str] = &["job_runs"];

pub fn router(rt: Arc<Runtime>) -> Router {
    Router::new().route("/api/ingest/{table}", post(ingest)).with_state(rt)
}

#[derive(Deserialize)]
pub struct Body {
    pub source: String,
    pub rows: Vec<Map<String, Value>>,
}

pub fn table(name: &str) -> Option<&'static Table> {
    TABLES.iter().copied().find(|t| t.name == name && !BLOCKED.contains(&t.name))
}

/// Zdroj: malá písmena, číslice a pomlčky; nesmí se vydávat za ruční zápis ani za modul.
pub fn check_source(source: &str, module_ids: &[&str]) -> Result<()> {
    let ok = !source.is_empty()
        && source.len() <= 40
        && source.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !ok {
        bail!("source: 1–40 znaků a-z, 0-9, -");
    }
    if source == SOURCE_MANUAL || module_ids.contains(&source) {
        bail!("source {source} patří jádru nebo modulu, zvol vlastní (např. n8n-sheet)");
    }
    Ok(())
}

/// Převede řádky JSON na DataFrame podle schématu tabulky.
pub fn rows_df(t: &Table, source: &str, rows: &[Map<String, Value>]) -> Result<DataFrame> {
    if rows.is_empty() {
        bail!("rows je prázdné");
    }
    if rows.len() > MAX_ROWS {
        bail!("nejvýš {MAX_ROWS} řádků v jednom požadavku");
    }
    let has = |c: &str| t.column(c).is_some();
    let mut cols = vec![];
    for c in t.columns {
        let mut vals: Vec<Value> = Vec::with_capacity(rows.len());
        for (i, r) in rows.iter().enumerate() {
            let v = match c.name {
                "athlete_id" => json!(DEFAULT_ATHLETE),
                "source" => json!(source),
                "id" if has("external_id") => {
                    let ext = r.get("external_id").and_then(value_text).ok_or_else(|| anyhow!("řádek {i}: chybí external_id"))?;
                    json!(record_id(source, &ext))
                }
                name => r.get(name).cloned().unwrap_or(Value::Null),
            };
            vals.push(v);
        }
        cols.push(series(c.name, c.kind, &vals)?.into_column());
    }
    for (i, r) in rows.iter().enumerate() {
        for k in r.keys() {
            if !has(k) || matches!(k.as_str(), "athlete_id" | "source") || (k == "id" && has("external_id")) {
                bail!("řádek {i}: sloupec {k} nejde zapsat do {}", t.name);
            }
        }
    }
    let df = DataFrame::new(cols)?;
    for k in t.key {
        if df.column(k)?.null_count() > 0 {
            bail!("klíčový sloupec {k} musí být vyplněný ve všech řádcích");
        }
    }
    let keys: Vec<String> = t.key.iter().map(|k| k.to_string()).collect();
    if df.select(keys.clone())?.is_duplicated()?.any() {
        bail!("duplicitní klíč ({}) v jednom požadavku", keys.join(", "));
    }
    Ok(df)
}

fn value_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn series(name: &str, kind: Kind, vals: &[Value]) -> Result<Series> {
    let bad = |i: usize, what: &str| anyhow!("řádek {i}: {name} musí být {what}");
    Ok(match kind {
        Kind::Text => {
            let mut v: Vec<Option<String>> = Vec::with_capacity(vals.len());
            for (i, x) in vals.iter().enumerate() {
                v.push(match x {
                    Value::Null => None,
                    Value::String(s) if s.chars().count() <= 10_000 => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => return Err(bad(i, "text (do 10 000 znaků)")),
                });
            }
            Series::new(name.into(), v)
        }
        Kind::Int => {
            let mut v: Vec<Option<i64>> = Vec::with_capacity(vals.len());
            for (i, x) in vals.iter().enumerate() {
                v.push(match x {
                    Value::Null => None,
                    Value::Number(n) => Some(n.as_i64().ok_or_else(|| bad(i, "celé číslo"))?),
                    _ => return Err(bad(i, "celé číslo")),
                });
            }
            Series::new(name.into(), v)
        }
        Kind::Float => {
            let mut v: Vec<Option<f64>> = Vec::with_capacity(vals.len());
            for (i, x) in vals.iter().enumerate() {
                v.push(match x {
                    Value::Null => None,
                    Value::Number(n) => Some(n.as_f64().filter(|f| f.is_finite()).ok_or_else(|| bad(i, "číslo"))?),
                    _ => return Err(bad(i, "číslo")),
                });
            }
            Series::new(name.into(), v)
        }
    })
}

fn err(status: StatusCode, msg: impl std::fmt::Display) -> Response {
    (status, Json(json!({ "error": msg.to_string() }))).into_response()
}

async fn ingest(State(rt): State<Arc<Runtime>>, UrlPath(name): UrlPath<String>, body: Result<Json<Body>, axum::extract::rejection::JsonRejection>) -> Response {
    let Some(t) = table(&name) else { return err(StatusCode::NOT_FOUND, format!("neznámá tabulka {name}")) };
    let Json(body) = match body {
        Ok(b) => b,
        Err(e) => return err(StatusCode::BAD_REQUEST, format!("tělo musí být JSON {{source, rows}}: {e}")),
    };
    let ids: Vec<&str> = rt.modules().iter().map(|m| m.manifest().id).collect();
    if let Err(e) = check_source(&body.source, &ids) {
        return err(StatusCode::BAD_REQUEST, e);
    }
    let df = match rows_df(t, &body.source, &body.rows) {
        Ok(df) => df,
        Err(e) => return err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    };
    let n = df.height();
    match rt.store.upsert(t, df) {
        Ok(_) => {
            audit("ingest", &format!("{}: {n} řádků ze zdroje {}", t.name, body.source));
            Json(json!({ "table": t.name, "source": body.source, "rows": n })).into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        schema::{HEALTH_DAILY, PLAN_ENTRIES},
        store::{tests::TempDir, Store},
        web::{col_f64, col_str},
    };

    fn rows(v: Value) -> Vec<Map<String, Value>> {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn zdroj() {
        assert!(check_source("n8n-sheet", &["garmin-bridge"]).is_ok());
        assert!(check_source("garmin-bridge", &["garmin-bridge"]).is_err());
        assert!(check_source("manual", &[]).is_err());
        assert!(check_source("N8N", &[]).is_err());
        assert!(check_source("", &[]).is_err());
    }

    #[test]
    fn tabulky() {
        assert!(table("plan_entries").is_some());
        assert!(table("job_runs").is_none());
        assert!(table("users").is_none());
    }

    #[test]
    fn plan_z_n8n() {
        let df = rows_df(
            &PLAN_ENTRIES,
            "n8n-sheet",
            &rows(json!([
                {"external_id": "2026-01-05", "date": "2026-01-05", "text": "10 km volně", "status": "planned"},
                {"external_id": 42, "date": "2026-01-06", "text": "volno", "rpe": 3}
            ])),
        )
        .unwrap();
        assert_eq!(col_str(&df, "id"), vec!["n8n-sheet:2026-01-05", "n8n-sheet:42"]);
        assert_eq!(col_str(&df, "source"), vec!["n8n-sheet"; 2]);
        assert_eq!(col_f64(&df, "rpe"), vec![None, Some(3.0)]);

        let dir = TempDir::new("ingest");
        let store = Store::open(&dir.0).unwrap();
        store.upsert(&PLAN_ENTRIES, df).unwrap();
        assert_eq!(store.read(&PLAN_ENTRIES).unwrap().unwrap().height(), 2);
    }

    #[test]
    fn odmitne_spatne_radky() {
        let e = |v: Value| rows_df(&PLAN_ENTRIES, "x", &rows(v)).unwrap_err().to_string();
        assert!(e(json!([{"date": "2026-01-05"}])).contains("external_id"));
        assert!(e(json!([{"external_id": "1", "hack": 1}])).contains("hack"));
        assert!(e(json!([{"external_id": "1", "source": "manual"}])).contains("source"));
        assert!(e(json!([{"external_id": "1", "id": "manual:1"}])).contains("id"));
        assert!(e(json!([{"external_id": "1", "rpe": "hodně"}])).contains("rpe"));
        assert!(e(json!([{"external_id": "1"}, {"external_id": "1"}])).contains("duplicitní"));
        assert!(e(json!([])).contains("prázdné"));
        // tabulka bez id: klíč je source + date
        let h = rows_df(&HEALTH_DAILY, "oura", &rows(json!([{"date": "2026-01-05", "hrv_avg": 61.5}]))).unwrap();
        assert_eq!(col_f64(&h, "hrv_avg"), vec![Some(61.5)]);
        assert!(rows_df(&HEALTH_DAILY, "oura", &rows(json!([{"hrv_avg": 61.5}]))).is_err(), "chybí klíč date");
    }
}
