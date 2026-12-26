//! JSON API aktivit pro webovou aplikaci: seznam s filtrem a stránkováním a detail aktivity
//! (souhrn, kola, zóny, časové řady zúžené pro grafy, data modulů jako mapa).

use crate::{
    activities, calendar,
    detail::smooth,
    runtime::Runtime,
    schema::{ACTIVITIES, ACTIVITY_LAPS},
    web::{col_f64, col_str},
};
use anyhow::Result;
use axum::{
    extract::{Path as UrlPath, Query, State},
    http::StatusCode,
    response::{IntoResponse, Json, Response},
    routing::get,
    Router,
};
use polars::prelude::*;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};

/// Nejvýš tolik bodů časové řady jde do grafů a mapy.
pub const MAX_POINTS: usize = 1200;
const PER_PAGE: usize = 30;

pub fn router(rt: Arc<Runtime>) -> Router {
    Router::new()
        .route("/api/v1/aktivity", get(list).post(create))
        .route("/api/v1/aktivity/{id}", get(detail).delete(remove))
        .with_state(rt)
}

/// Ručně zapsaná aktivita: `{date, time, type, name, distance_km, duration, avg_hr, max_hr, elevation_m, kcal}`.
async fn create(State(rt): State<Arc<Runtime>>, Json(v): Json<serde_json::Value>) -> Response {
    let f = crate::calendar_api::fields(&v);
    match crate::manual::activity_row(&f).and_then(|row| {
        let id = col_str(&row, "id").into_iter().next().unwrap_or_default();
        rt.store.upsert(&ACTIVITIES, row).map(|_| id)
    }) {
        Ok(id) => {
            crate::audit::audit("aktivita-zapsana", f.get("date").map(String::as_str).unwrap_or(""));
            (StatusCode::CREATED, Json(serde_json::json!({ "id": id }))).into_response()
        }
        Err(e) => bad(e),
    }
}

/// Smazat jde jen ručně zapsanou aktivitu (z Garminu by ji další synchronizace vrátila).
async fn remove(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    match crate::manual::delete_manual(&rt, &ACTIVITIES, &id) {
        Ok(()) => {
            crate::audit::audit("data-smazano", &format!("activities {id}"));
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => bad(e),
    }
}

fn bad(e: anyhow::Error) -> Response {
    (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": format!("{e:#}") }))).into_response()
}

#[derive(Serialize, Debug)]
pub struct TypeItem {
    pub id: &'static str,
    pub label: &'static str,
}

fn err(e: anyhow::Error) -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response()
}

// ---------- seznam ----------

#[derive(Deserialize, Default)]
pub struct ListQuery {
    /// Skupina typu: `beh`, `kolo`, `plavani`, `chuze`, `posilovani`, `jine`; prázdné = vše.
    pub typ: Option<String>,
    /// Hledání v názvu (bez ohledu na velikost písmen).
    pub q: Option<String>,
    pub od: Option<String>,
    pub r#do: Option<String>,
    pub strana: Option<usize>,
}

#[derive(Serialize, Debug)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub start: String,
    pub date: String,
    #[serde(rename = "type")]
    pub typ: String,
    pub group: &'static str,
    pub source: String,
    pub distance_m: Option<f64>,
    pub duration_s: Option<f64>,
    pub avg_speed: Option<f64>,
    pub avg_hr: Option<f64>,
    pub elevation_m: Option<f64>,
}

#[derive(Serialize, Debug)]
pub struct Totals {
    pub count: usize,
    pub distance_m: f64,
    pub duration_s: f64,
    pub elevation_m: f64,
}

#[derive(Serialize, Debug)]
pub struct List {
    pub items: Vec<Item>,
    pub page: usize,
    pub pages: usize,
    pub totals: Totals,
    /// Skupiny typů, které se v datech vyskytují (pro filtr).
    pub groups: Vec<&'static str>,
    /// Typy pro ruční zápis a zda ho uživatel smí.
    pub types: Vec<TypeItem>,
    pub can_write: bool,
}

/// Skupina typu aktivity pro filtr a ikonu.
pub fn group(typ: &str) -> &'static str {
    match typ {
        t if t.contains("running") => "beh",
        t if t.contains("cycling") || t.contains("biking") => "kolo",
        t if t.contains("swim") => "plavani",
        "walking" | "hiking" => "chuze",
        t if t.contains("strength") => "posilovani",
        _ => "jine",
    }
}

fn load(rt: &Runtime) -> Result<DataFrame> {
    let trust = rt.trust();
    let trust: Vec<&str> = trust.iter().map(String::as_str).collect();
    Ok(match rt.store.read(&ACTIVITIES)? {
        Some(df) => {
            activities::dedupe(&df, &trust)?.lazy().sort(["start"], SortMultipleOptions::default().with_order_descending(true)).collect()?
        }
        None => DataFrame::empty(),
    })
}

fn items(df: &DataFrame) -> Vec<Item> {
    let c = |k| col_str(df, k);
    let n = |k| col_f64(df, k);
    let (id, name, start, date, typ, src) = (c("id"), c("name"), c("start"), c("date"), c("type"), c("source"));
    let (dist, dur, spd, hr, el) = (n("distance_m"), n("duration_s"), n("avg_speed"), n("avg_hr"), n("elevation_m"));
    (0..df.height())
        .map(|i| Item {
            id: id[i].clone(),
            name: name[i].clone(),
            start: start[i].clone(),
            date: date[i].clone(),
            group: group(&typ[i]),
            typ: typ[i].clone(),
            source: src[i].clone(),
            distance_m: dist[i],
            duration_s: dur[i],
            avg_speed: spd[i],
            avg_hr: hr[i],
            elevation_m: el[i],
        })
        .collect()
}

/// Filtr, součty a jedna stránka seznamu (aktivity seřazené od nejnovější).
pub fn filter(all: Vec<Item>, q: &ListQuery) -> List {
    let mut groups: Vec<&'static str> = Vec::new();
    for g in ["beh", "kolo", "plavani", "chuze", "posilovani", "jine"] {
        if all.iter().any(|i| i.group == g) {
            groups.push(g);
        }
    }
    let typ = q.typ.as_deref().filter(|s| !s.is_empty());
    let text = q.q.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let (od, dd) = (q.od.as_deref().filter(|s| !s.is_empty()), q.r#do.as_deref().filter(|s| !s.is_empty()));
    let hits: Vec<Item> = all
        .into_iter()
        .filter(|i| typ.is_none_or(|t| i.group == t))
        .filter(|i| text.as_ref().is_none_or(|t| i.name.to_lowercase().contains(t)))
        .filter(|i| od.is_none_or(|d| i.date.as_str() >= d) && dd.is_none_or(|d| i.date.as_str() <= d))
        .collect();
    let totals = Totals {
        count: hits.len(),
        distance_m: hits.iter().filter_map(|i| i.distance_m).sum(),
        duration_s: hits.iter().filter_map(|i| i.duration_s).sum(),
        elevation_m: hits.iter().filter_map(|i| i.elevation_m).sum(),
    };
    let pages = hits.len().div_ceil(PER_PAGE).max(1);
    let page = q.strana.unwrap_or(1).clamp(1, pages);
    let items = hits.into_iter().skip((page - 1) * PER_PAGE).take(PER_PAGE).collect();
    List {
        items,
        page,
        pages,
        totals,
        groups,
        types: crate::manual::ACTIVITY_TYPES.iter().map(|(id, label)| TypeItem { id, label }).collect(),
        can_write: crate::auth::may("activities:write"),
    }
}

async fn list(State(rt): State<Arc<Runtime>>, Query(q): Query<ListQuery>) -> Response {
    match load(&rt) {
        Ok(df) => Json(filter(items(&df), &q)).into_response(),
        Err(e) => err(e),
    }
}

// ---------- detail ----------

#[derive(Serialize, Debug)]
pub struct Lap {
    pub lap: u32,
    pub distance_m: Option<f64>,
    pub duration_s: Option<f64>,
    pub avg_speed: Option<f64>,
    pub avg_hr: Option<f64>,
    pub max_hr: Option<f64>,
    pub elevation_m: Option<f64>,
    /// Typ úseku z hodinek (`INTERVAL`, `RECOVERY`, …); `None` u starších kol a aktivit bez struktury.
    pub intensity: Option<String>,
    /// Průměrná kadence v krocích za minutu.
    pub cadence: Option<f64>,
}

#[derive(Serialize, Debug)]
pub struct Zones {
    /// Hranice zón platné v den aktivity (laktátový test, jinak % z max. tepu) a jejich původ.
    #[serde(flatten)]
    pub zones: crate::zones::Resolved,
    pub seconds: [f64; 5],
}

/// Časové řady zúžené na nejvýš [`MAX_POINTS`] bodů; všechna pole mají stejnou délku.
#[derive(Serialize, Debug, Default)]
pub struct Streams {
    /// Sekundy od startu.
    pub t: Vec<f64>,
    /// Uběhnutá vzdálenost v metrech (`None`, když ji zdroj nedodal).
    pub distance_m: Option<Vec<Option<f64>>>,
    pub hr: Vec<Option<f64>>,
    /// Tempo v s/km, vyhlazené přes 30 s; stání a nesmysly (mimo 2:30–15:00) vynechané.
    pub pace: Vec<Option<f64>>,
    pub elevation: Vec<Option<f64>>,
    pub cadence: Vec<Option<f64>>,
    pub lat: Vec<Option<f64>>,
    pub lon: Vec<Option<f64>>,
}

#[derive(Serialize, Debug)]
pub struct Detail {
    pub activity: serde_json::Value,
    pub plan: Option<String>,
    pub laps: Vec<Lap>,
    pub zones: Option<Zones>,
    /// `None` = časová řada se ještě nestáhla, prázdné `t` = zdroj ji nedodal.
    pub streams: Option<Streams>,
    pub modules: serde_json::Map<String, serde_json::Value>,
}

/// Rovnoměrný výběr nejvýš `max` indexů z `n`, vždy včetně posledního.
pub fn sample(n: usize, max: usize) -> Vec<usize> {
    if n <= max {
        return (0..n).collect();
    }
    let step = n.div_ceil(max);
    let mut v: Vec<usize> = (0..n).step_by(step).collect();
    if v.last() != Some(&(n - 1)) {
        v.push(n - 1);
    }
    v
}

fn round(v: Option<f64>, d: i32) -> Option<f64> {
    let k = 10f64.powi(d);
    v.filter(|x| x.is_finite()).map(|x| (x * k).round() / k)
}

pub fn streams(st: &DataFrame) -> Result<Streams> {
    let st = st.clone().lazy().sort(["t"], Default::default()).collect()?;
    let n = |k| col_f64(&st, k);
    let (t, hr, spd, ele, cad, dist, lat, lon) =
        (n("t"), n("hr"), n("speed"), n("elevation"), n("cadence"), n("distance_m"), n("lat"), n("lon"));
    let pace_raw: Vec<Option<f64>> = spd.iter().map(|v| v.filter(|s| (1.1..=6.7).contains(s)).map(|s| 1000.0 / s)).collect();
    let pace = smooth(&t, &pace_raw, 30.0);
    let idx = sample(st.height(), MAX_POINTS);
    let pick = |v: &[Option<f64>], d: i32| idx.iter().map(|&i| round(v[i], d)).collect::<Vec<_>>();
    let has_dist = dist.iter().any(Option::is_some);
    Ok(Streams {
        t: idx.iter().map(|&i| t[i].unwrap_or(0.0)).collect(),
        distance_m: has_dist.then(|| pick(&dist, 1)),
        hr: pick(&hr, 0),
        pace: pick(&pace, 1),
        elevation: pick(&ele, 1),
        cadence: pick(&cad, 0),
        lat: pick(&lat, 6),
        lon: pick(&lon, 6),
    })
}

fn one(rt: &Runtime, id: &str) -> Result<Option<Detail>> {
    let Some(all) = rt.store.read(&ACTIVITIES)? else { return Ok(None) };
    let a = all.lazy().filter(col("id").eq(lit(id))).collect()?;
    if a.height() == 0 {
        return Ok(None);
    }
    // řádek aktivity jako objekt: všechny sloupce, chybějící hodnoty = null
    let mut activity = serde_json::Map::new();
    for c in a.get_columns() {
        let v = match c.get(0) {
            Ok(AnyValue::Null) | Err(_) => serde_json::Value::Null,
            Ok(AnyValue::String(s)) => s.into(),
            Ok(AnyValue::StringOwned(s)) => s.as_str().into(),
            Ok(v) => v.extract::<f64>().map_or(serde_json::Value::Null, |f| serde_json::json!(f)),
        };
        activity.insert(c.name().to_string(), v);
    }
    let typ = col_str(&a, "type").first().cloned().unwrap_or_default();
    activity.insert("group".into(), group(&typ).into());

    // položka plánu, ke které aktivita patří
    let date = col_str(&a, "date").first().cloned().unwrap_or_default();
    let plans = calendar::load_plans(rt, &date, &date)?;
    let acts = calendar::load_acts(rt, &date, &date)?;
    let paired: HashMap<String, (String, bool)> = calendar::pair(&plans, &acts);
    let plan =
        paired.iter().find(|(_, (aid, _))| aid == id).and_then(|(pid, _)| plans.iter().find(|p| &p.id == pid)).map(|p| p.text.clone());

    let mut laps = vec![];
    if let Some(df) = rt.store.read(&ACTIVITY_LAPS)? {
        let df = df.lazy().filter(col("activity_id").eq(lit(id))).sort(["lap"], Default::default()).collect()?;
        let n = |k| col_f64(&df, k);
        let (lap, dist, dur, spd, hr, mx, el, cad) = (
            n("lap"),
            n("distance_m"),
            n("duration_s"),
            n("avg_speed"),
            n("avg_hr"),
            n("max_hr"),
            n("elevation_m"),
            n("avg_cadence"),
        );
        let kind = col_str(&df, "intensity");
        laps = (0..df.height())
            .map(|i| Lap {
                lap: lap[i].unwrap_or(i as f64 + 1.0) as u32,
                distance_m: dist[i],
                duration_s: dur[i],
                avg_speed: spd[i],
                avg_hr: hr[i],
                max_hr: mx[i],
                elevation_m: el[i],
                intensity: kind.get(i).filter(|k| !k.is_empty()).cloned(),
                cadence: cad.get(i).copied().flatten(),
            })
            .collect();
    }

    let (mut zones, mut series) = (None, None);
    if let Some(st) = rt.store.read_stream(id)? {
        if st.height() > 1 {
            let sorted = st.clone().lazy().sort(["t"], Default::default()).collect()?;
            let (t, hr) = (col_f64(&sorted, "t"), col_f64(&sorted, "hr"));
            if hr.iter().any(Option::is_some) {
                let z = crate::zones::for_date(rt, &date);
                zones = Some(Zones { seconds: crate::zones::seconds(&t, &hr, &z.bounds), zones: z });
            }
            series = Some(streams(&st)?);
        } else {
            series = Some(Streams::default());
        }
    }

    Ok(Some(Detail { activity: activity.into(), plan, laps, zones, streams: series, modules: rt.activity_data(id) }))
}

async fn detail(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    match one(&rt, &id) {
        Ok(Some(d)) => Json(d).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "aktivita neexistuje").into_response(),
        Err(e) => err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, date: &str, typ: &str, name: &str, km: f64) -> Item {
        Item {
            id: id.into(),
            name: name.into(),
            start: format!("{date} 07:00:00"),
            date: date.into(),
            group: group(typ),
            typ: typ.into(),
            source: "x".into(),
            distance_m: Some(km * 1000.0),
            duration_s: Some(km * 300.0),
            avg_speed: None,
            avg_hr: None,
            elevation_m: Some(10.0),
        }
    }

    #[test]
    fn skupiny_typu() {
        assert_eq!(group("trail_running"), "beh");
        assert_eq!(group("road_biking"), "kolo");
        assert_eq!(group("lap_swimming"), "plavani");
        assert_eq!(group("hiking"), "chuze");
        assert_eq!(group("yoga"), "jine");
    }

    #[test]
    fn filtr_a_strankovani() {
        let mut all: Vec<Item> = (0..65).map(|i| item(&format!("r{i}"), "2026-03-10", "running", "Ranní klus", 10.0)).collect();
        all.push(item("k1", "2026-03-11", "cycling", "Kolo do práce", 20.0));
        let l = filter(all, &ListQuery::default());
        assert_eq!((l.page, l.pages, l.items.len(), l.totals.count), (1, 3, 30, 66));
        assert_eq!(l.groups, ["beh", "kolo"]);

        let all: Vec<Item> = vec![item("a", "2026-03-01", "running", "Ranní KLUS", 8.0), item("b", "2026-03-05", "cycling", "Kolo", 20.0)];
        let q = |typ: &str, text: &str, od: &str| ListQuery {
            typ: Some(typ.into()),
            q: Some(text.into()),
            od: Some(od.into()),
            r#do: None,
            strana: Some(9),
        };
        let l = filter(all, &q("beh", "klus", ""));
        assert_eq!(l.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["a"]);
        assert_eq!(l.page, 1, "stránka mimo rozsah se ořízne");
        assert_eq!(l.totals.distance_m, 8000.0);
    }

    #[test]
    fn vyber_bodu() {
        assert_eq!(sample(5, 10), [0, 1, 2, 3, 4]);
        let s = sample(10_001, 1000);
        assert!(s.len() <= 1001);
        assert_eq!(s[0], 0);
        assert_eq!(*s.last().unwrap(), 10_000);
    }

    #[test]
    fn casove_rady() {
        let st = df!(
            "t" => [2.0, 0.0, 1.0],
            "hr" => [Some(140.0), Some(120.0), None],
            "speed" => [3.0, 0.2, 3.0],
            "elevation" => [200.0, 201.0, 202.5],
            "cadence" => [170.0, 168.0, 171.0],
            "distance_m" => [6.0, 0.0, 3.0],
            "lat" => [50.1, 50.0, 50.05],
            "lon" => [14.1, 14.0, 14.05],
        )
        .unwrap();
        let s = streams(&st).unwrap();
        assert_eq!(s.t, [0.0, 1.0, 2.0], "seřazeno podle času");
        assert_eq!(s.hr, [Some(120.0), None, Some(140.0)]);
        assert_eq!(s.pace[0], None, "stání se do tempa nepočítá");
        assert_eq!(s.pace[2], Some(333.3));
        assert_eq!(s.distance_m.as_deref(), Some(&[Some(0.0), Some(3.0), Some(6.0)][..]));
    }
}
