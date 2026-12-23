//! Modul `body` (#112): složení těla (bioimpedance) s historií.
//!
//! Měření jdou do kanonické tabulky `body_composition`: ručně, nebo z obrázku protokolu přes OCR
//! (Tesseract, viz [`ocr`]). Import nic neukládá, jen vrátí návrh k ruční kontrole. Mazat jde jen
//! vlastní záznamy (zdroj `body`).
pub mod ocr;

use anyhow::{bail, Result};
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path as UrlPath, State},
    http::StatusCode,
    response::{IntoResponse, Json, Response},
    routing::{get, post},
    Router,
};
use chrono::NaiveDate;
use polars::prelude::*;
use runlab_core::{
    audit::audit,
    module::{Capability, Manifest, Module, NavEntry},
    runtime::Runtime,
    schema::{record_id, BODY_COMPOSITION, DEFAULT_ATHLETE},
    web::{col_f64, col_str},
};
use serde::Serialize;
use std::{collections::BTreeMap, sync::Arc};

pub const ID: &str = "body";

static MANIFEST: Manifest = Manifest {
    id: ID,
    name: "Složení těla",
    description: "Měření složení těla (hmotnost, tuk, svalová hmota, viscerální tuk…) s vývojem v čase; ruční zápis nebo import z obrázku protokolu (OCR).",
    version: 1,
    capabilities: &[Capability::View],
    config: &[],
    permissions: &["body:read", "body:write"],
    nav: &[NavEntry { label: "Složení těla", path: "" }],
    default_enabled: true,
};

/// Číselné sloupce měření s popisky a jednotkami (pořadí = pořadí ve formuláři).
pub const METRICS: &[(&str, &str, &str)] = &[
    ("weight_kg", "Hmotnost", "kg"),
    ("body_fat_pct", "Tělesný tuk", "%"),
    ("fat_mass_kg", "Tuk", "kg"),
    ("muscle_mass_kg", "Svalová hmota (SLM)", "kg"),
    ("lean_mass_kg", "Hmota bez tuku (LBM)", "kg"),
    ("water_kg", "Voda (TBW)", "kg"),
    ("protein_kg", "Proteiny", "kg"),
    ("minerals_kg", "Minerály", "kg"),
    ("bmi", "BMI", ""),
    ("visceral_level", "Viscerální tuk (hladina)", ""),
    ("visceral_area_cm2", "Viscerální tuk (plocha)", "cm²"),
    ("waist_cm", "Obvod pasu", "cm"),
    ("whr", "Poměr pas/boky (WHR)", ""),
    ("bmr_kcal", "Bazální metabolismus", "kcal"),
    ("tee_kcal", "Celkový denní výdej", "kcal"),
    ("body_age", "Metabolický věk", "let"),
    ("impedance", "Impedance", "Ω"),
    ("height_cm", "Výška", "cm"),
];

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Measurement {
    pub id: String,
    pub source: String,
    pub date: String,
    pub values: BTreeMap<String, f64>,
    pub note: String,
}

pub fn load(rt: &Runtime) -> Result<Vec<Measurement>> {
    let Some(df) = rt.store.read(&BODY_COMPOSITION)? else {
        return Ok(vec![]);
    };
    let (ids, src, date, note) = (col_str(&df, "id"), col_str(&df, "source"), col_str(&df, "date"), col_str(&df, "note"));
    let cols: Vec<(&str, Vec<Option<f64>>)> = METRICS.iter().map(|(k, _, _)| (*k, col_f64(&df, k))).collect();
    let mut out: Vec<Measurement> = (0..df.height())
        .map(|i| Measurement {
            id: ids[i].clone(),
            source: src[i].clone(),
            date: date[i].clone(),
            values: cols.iter().filter_map(|(k, v)| v[i].map(|x| (k.to_string(), x))).collect(),
            note: note[i].clone(),
        })
        .collect();
    out.sort_by(|a, b| b.date.cmp(&a.date).then(a.id.cmp(&b.id)));
    Ok(out)
}

/// Řádek ručního měření; id podle data, takže druhý zápis téhož dne přepíše první.
pub fn manual_row(v: &serde_json::Value) -> Result<DataFrame> {
    let date = v.get("date").and_then(|d| d.as_str()).unwrap_or("").trim();
    let Ok(d) = NaiveDate::parse_from_str(date, "%Y-%m-%d") else {
        bail!("Datum měření ve tvaru RRRR-MM-DD.");
    };
    let note = v.get("note").and_then(|n| n.as_str()).unwrap_or("").trim();
    if note.chars().count() > 300 {
        bail!("Poznámka je delší než 300 znaků.");
    }
    let mut cols = vec![
        Column::new("id".into(), [record_id(ID, &d.to_string())]),
        Column::new("athlete_id".into(), [DEFAULT_ATHLETE]),
        Column::new("source".into(), [ID]),
        Column::new("date".into(), [d.to_string()]),
        Column::new("note".into(), [note]),
    ];
    let mut any = false;
    for (k, label, _) in METRICS {
        let x = match v.get(*k) {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::Number(n)) => n.as_f64(),
            Some(serde_json::Value::String(s)) if s.trim().is_empty() => None,
            Some(serde_json::Value::String(s)) => match s.trim().replace(',', ".").parse::<f64>() {
                Ok(x) => Some(x),
                Err(_) => bail!("{label}: není číslo."),
            },
            Some(_) => bail!("{label}: není číslo."),
        };
        if let Some(x) = x {
            if !x.is_finite() || x <= 0.0 || x > 10_000.0 {
                bail!("{label}: nesmyslná hodnota.");
            }
            any = true;
        }
        cols.push(Column::new((*k).into(), [x]));
    }
    if !any {
        bail!("Vyplň aspoň jednu hodnotu.");
    }
    Ok(DataFrame::new(cols)?)
}

#[derive(Serialize)]
struct Data {
    metrics: Vec<MetricInfo>,
    measurements: Vec<Measurement>,
    can_write: bool,
    ocr: bool,
}
#[derive(Serialize)]
struct MetricInfo {
    key: &'static str,
    label: &'static str,
    unit: &'static str,
}

fn json_err(code: StatusCode, msg: String) -> Response {
    (code, Json(serde_json::json!({ "error": msg }))).into_response()
}

async fn data_route(State(rt): State<Arc<Runtime>>) -> Response {
    match load(&rt) {
        Ok(m) => Json(Data {
            metrics: METRICS.iter().map(|(key, label, unit)| MetricInfo { key, label, unit }).collect(),
            measurements: m,
            can_write: runlab_core::auth::may("body:write"),
            ocr: ocr::available(),
        })
        .into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

async fn data_create(State(rt): State<Arc<Runtime>>, Json(v): Json<serde_json::Value>) -> Response {
    match manual_row(&v).and_then(|row| rt.store.upsert(&BODY_COMPOSITION, row)) {
        Ok(_) => {
            audit("body-ulozeno", v.get("date").and_then(|d| d.as_str()).unwrap_or(""));
            StatusCode::CREATED.into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

async fn data_delete(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    if !id.starts_with(&format!("{ID}:")) {
        return json_err(StatusCode::BAD_REQUEST, "Smazat jde jen měření zapsané tady.".into());
    }
    match rt.store.delete_ids(&BODY_COMPOSITION, std::slice::from_ref(&id)) {
        Ok(_) => {
            audit("body-smazano", &id);
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

/// Obrázek protokolu v těle požadavku → návrh hodnot (nic se neukládá).
async fn import(body: Bytes) -> Response {
    if body.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "Chybí obrázek.".into());
    }
    match tokio::task::spawn_blocking(move || ocr::recognize(&body)).await {
        Ok(Ok(r)) => Json(r).into_response(),
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, format!("{e:#}")),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub struct Body;

impl Module for Body {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }
    fn router(&self, rt: Arc<Runtime>) -> Option<Router> {
        Some(
            Router::new()
                .route("/data", get(data_route).post(data_create))
                .route("/data/{id}", axum::routing::delete(data_delete))
                .route("/import", post(import).layer(DefaultBodyLimit::max(15 * 1024 * 1024)))
                .with_state(rt),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runlab_core::store::Store;
    use serde_json::json;

    #[test]
    fn rucni_mereni() {
        let r = manual_row(&json!({"date": "2026-03-01", "weight_kg": "80,5", "body_fat_pct": 18, "whr": ""})).unwrap();
        assert_eq!(col_str(&r, "id"), ["body:2026-03-01"]);
        assert_eq!(col_f64(&r, "weight_kg"), [Some(80.5)]);
        assert_eq!(col_f64(&r, "body_fat_pct"), [Some(18.0)]);
        assert_eq!(col_f64(&r, "whr"), [None]);
        assert!(manual_row(&json!({"date": "1.3.2026", "weight_kg": 80})).is_err());
        assert!(manual_row(&json!({"date": "2026-03-01"})).is_err(), "bez hodnot");
        assert!(manual_row(&json!({"date": "2026-03-01", "weight_kg": "osmdesát"})).is_err());
        assert!(manual_row(&json!({"date": "2026-03-01", "weight_kg": -1})).is_err());
    }

    #[test]
    fn historie_a_mazani() {
        let dir = std::env::temp_dir().join(format!("runlab-body-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rt = Runtime::with_env(Store::open(&dir).unwrap(), vec![Arc::new(Body)], Box::new(|_| None)).unwrap();
        for (d, w) in [("2026-01-10", 82.0), ("2026-03-01", 80.0), ("2026-01-10", 81.5)] {
            rt.store.upsert(&BODY_COMPOSITION, manual_row(&json!({"date": d, "weight_kg": w})).unwrap()).unwrap();
        }
        let m = load(&rt).unwrap();
        assert_eq!(m.iter().map(|m| m.date.as_str()).collect::<Vec<_>>(), ["2026-03-01", "2026-01-10"], "nejnovější první, den jen jednou");
        assert_eq!(m[1].values["weight_kg"], 81.5);
        rt.store.delete_ids(&BODY_COMPOSITION, &["body:2026-03-01".to_string()]).unwrap();
        assert_eq!(load(&rt).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
