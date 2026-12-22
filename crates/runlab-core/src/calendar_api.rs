//! JSON API kalendáře pro webovou aplikaci: měsíc po týdnech (plán proti skutečnosti, blokace,
//! závody) a zápis položek plánu a blokací. Zápisy používají stejné kontroly jako formuláře.
use crate::{
    activity_api::group,
    audit::audit,
    auth::may,
    calendar::{
        act_kind, add_months, block_row, load_acts, load_blocks, load_plans, load_races, month_start, pair, plan_kind, BLOCK_KINDS,
    },
    manual::{delete_manual, find, plan_row, plan_update_row, F, PLAN_STATUS},
    runtime::Runtime,
    schema::{CALENDAR_BLOCKS, PLAN_ENTRIES, SOURCE_MANUAL},
    web::{col_f64, col_str},
};
use anyhow::{anyhow, bail, Result};
use axum::{
    extract::{Path as UrlPath, Query, State},
    http::StatusCode,
    response::{IntoResponse, Json, Response},
    routing::{get, post},
    Router,
};
use chrono::{Datelike, Duration, Local, NaiveDate};
use polars::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, sync::Arc};

pub fn router(rt: Arc<Runtime>) -> Router {
    Router::new()
        .route("/api/v1/kalendar", get(month))
        .route("/api/v1/kalendar/blokace", post(block_create))
        .route("/api/v1/kalendar/blokace/{id}", axum::routing::delete(block_delete))
        .route("/api/v1/plan", post(plan_create))
        .route("/api/v1/plan/{id}", post(plan_update).delete(plan_delete))
        .with_state(rt)
}

fn bad(e: anyhow::Error) -> Response {
    (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": format!("{e:#}") }))).into_response()
}

fn label(list: &[(&str, &'static str)], k: &str) -> &'static str {
    list.iter().find(|(x, _)| *x == k).map(|(_, l)| *l).unwrap_or("")
}

// ---------- čtení ----------

#[derive(Deserialize)]
pub struct MonthQuery {
    /// `YYYY-MM`; chybí = aktuální měsíc.
    pub mesic: Option<String>,
}

#[derive(Serialize, Debug)]
pub struct PlanItem {
    pub id: String,
    pub text: String,
    pub status: String,
    /// `done`, `missed` (minulý bez aktivity), `skipped`, `rest`, `planned`.
    pub state: &'static str,
    pub kind: &'static str,
    pub manual: bool,
    pub activity: Option<String>,
    /// Aktivita spárovaná automaticky (podle data a typu), ne ručně.
    pub auto: bool,
    pub rpe: Option<f64>,
    pub feeling: Option<String>,
}

#[derive(Serialize, Debug)]
pub struct ActItem {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub typ: String,
    pub group: &'static str,
    pub km: Option<f64>,
    pub paired: bool,
}

#[derive(Serialize, Debug)]
pub struct BlockRef {
    pub id: String,
    pub kind: String,
    pub label: &'static str,
    pub note: String,
}

#[derive(Serialize, Debug)]
pub struct Day {
    pub date: String,
    pub in_month: bool,
    pub block: Option<BlockRef>,
    pub races: Vec<String>,
    pub plans: Vec<PlanItem>,
    pub acts: Vec<ActItem>,
}

#[derive(Serialize, Debug)]
pub struct Week {
    pub week: String,
    pub days: Vec<Day>,
    /// Běžecké km.
    pub km: f64,
    pub planned: usize,
    pub done: usize,
}

#[derive(Serialize, Debug)]
pub struct Block {
    pub id: String,
    pub start: String,
    pub end: String,
    pub kind: String,
    pub label: &'static str,
    pub note: String,
    pub manual: bool,
}

#[derive(Serialize, Debug)]
pub struct Month {
    pub month: String,
    pub prev: String,
    pub next: String,
    pub today: String,
    pub weeks: Vec<Week>,
    pub blocks: Vec<Block>,
    pub can_write: bool,
    pub block_kinds: Vec<(&'static str, &'static str)>,
    pub plan_status: Vec<(&'static str, &'static str)>,
    /// Souhrn měsíce (jen dny v měsíci): běžecké km, splněné a plánované tréninky.
    pub km: f64,
    pub planned: usize,
    pub done: usize,
}

/// Měsíc po týdnech (pondělí–neděle), včetně přesahu do sousedních měsíců.
pub fn build(rt: &Runtime, start: NaiveDate, today: NaiveDate) -> Result<Month> {
    let first = start - Duration::days(start.weekday().num_days_from_monday() as i64);
    let next = add_months(start, 1);
    let last_of_month = next - Duration::days(1);
    let last = last_of_month + Duration::days(6 - last_of_month.weekday().num_days_from_monday() as i64);
    let (from, to) = (first.to_string(), last.to_string());
    let acts = load_acts(rt, &from, &to)?;
    let plans = load_plans(rt, &from, &to)?;
    let blocks = load_blocks(rt, &from, &to)?;
    let races = load_races(rt, &from, &to)?;
    let pairs = pair(&plans, &acts);
    let paired: HashMap<&String, ()> = pairs.values().map(|(a, _)| (a, ())).collect();

    // RPE, pocity a zdroj položek plánu (load_plans je nenese)
    let mut extra: HashMap<String, (Option<f64>, Option<String>, bool)> = HashMap::new();
    if let Some(df) = rt.store.read(&PLAN_ENTRIES)? {
        let df = df.lazy().filter(col("date").gt_eq(lit(from.as_str())).and(col("date").lt_eq(lit(to.as_str())))).collect()?;
        let (id, rpe, feel, src) = (col_str(&df, "id"), col_f64(&df, "rpe"), col_str(&df, "feeling"), col_str(&df, "source"));
        for i in 0..df.height() {
            extra.insert(id[i].clone(), (rpe[i], Some(feel[i].clone()).filter(|s| !s.is_empty()), src[i] == SOURCE_MANUAL));
        }
    }

    let mut weeks = vec![];
    let (mut m_km, mut m_plan, mut m_done) = (0.0, 0, 0);
    let mut d = first;
    while d <= last {
        let iso = d.iso_week();
        let mut w = Week { week: format!("{}-W{:02}", iso.year(), iso.week()), days: vec![], km: 0.0, planned: 0, done: 0 };
        for _ in 0..7 {
            let ds = d.to_string();
            let in_month = d.month() == start.month();
            let block = blocks.iter().find(|x| x.1 <= ds && ds <= x.2).map(|x| BlockRef {
                id: x.0.clone(),
                kind: x.3.clone(),
                label: label(BLOCK_KINDS, &x.3),
                note: x.4.clone(),
            });
            let mut day = Day {
                date: ds.clone(),
                in_month,
                block,
                races: races.iter().filter(|(rd, _)| *rd == ds).map(|(_, n)| n.clone()).collect(),
                plans: vec![],
                acts: vec![],
            };
            for p in plans.iter().filter(|p| p.date == ds) {
                let kind = plan_kind(&p.text);
                let pa = pairs.get(&p.id);
                let state = match (p.status.as_str(), pa) {
                    _ if kind == "rest" => "rest",
                    ("skipped", _) => "skipped",
                    ("done", _) | (_, Some(_)) => "done",
                    _ if d < today => "missed",
                    _ => "planned",
                };
                if kind != "rest" {
                    w.planned += 1;
                    m_plan += in_month as usize;
                }
                if state == "done" {
                    w.done += 1;
                    m_done += in_month as usize;
                }
                let (rpe, feeling, manual) = extra.get(&p.id).cloned().unwrap_or((None, None, false));
                day.plans.push(PlanItem {
                    id: p.id.clone(),
                    text: p.text.clone(),
                    status: p.status.clone(),
                    state,
                    kind,
                    manual,
                    activity: pa.map(|(a, _)| a.clone()),
                    auto: pa.is_some_and(|(_, auto)| *auto),
                    rpe,
                    feeling,
                });
            }
            for a in acts.iter().filter(|a| a.date == ds) {
                if act_kind(&a.typ) == "running" {
                    let k = a.km.unwrap_or(0.0);
                    w.km += k;
                    if in_month {
                        m_km += k;
                    }
                }
                day.acts.push(ActItem {
                    id: a.id.clone(),
                    name: a.name.clone(),
                    group: group(&a.typ),
                    typ: a.typ.clone(),
                    km: a.km,
                    paired: paired.contains_key(&a.id),
                });
            }
            w.days.push(day);
            d += Duration::days(1);
        }
        weeks.push(w);
    }

    Ok(Month {
        month: start.format("%Y-%m").to_string(),
        prev: add_months(start, -1).format("%Y-%m").to_string(),
        next: next.format("%Y-%m").to_string(),
        today: today.to_string(),
        weeks,
        blocks: blocks
            .iter()
            .map(|(id, s, e, k, n, src)| Block {
                id: id.clone(),
                start: s.clone(),
                end: e.clone(),
                kind: k.clone(),
                label: label(BLOCK_KINDS, k),
                note: n.clone(),
                manual: src == SOURCE_MANUAL,
            })
            .collect(),
        can_write: may("plan:write"),
        block_kinds: BLOCK_KINDS.to_vec(),
        plan_status: PLAN_STATUS.to_vec(),
        km: m_km,
        planned: m_plan,
        done: m_done,
    })
}

async fn month(State(rt): State<Arc<Runtime>>, Query(q): Query<MonthQuery>) -> Response {
    match build(&rt, month_start(q.mesic.as_deref()), Local::now().date_naive()) {
        Ok(m) => Json(m).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

// ---------- zápis ----------

/// JSON objekt → pole formuláře (čísla a null jako text), ať platí stejné kontroly jako u formulářů.
pub fn fields(v: &Value) -> F {
    let mut f = F::new();
    if let Some(o) = v.as_object() {
        for (k, v) in o {
            let s = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => String::new(),
            };
            f.insert(k.clone(), s);
        }
    }
    f
}

async fn plan_create(State(rt): State<Arc<Runtime>>, Json(v): Json<Value>) -> Response {
    let f = fields(&v);
    match plan_row(&f).and_then(|row| {
        let id = col_str(&row, "id").first().cloned().unwrap_or_default();
        rt.store.upsert(&PLAN_ENTRIES, row).map(|_| id)
    }) {
        Ok(id) => {
            audit("plan-zapsan", f.get("date").map(String::as_str).unwrap_or(""));
            (StatusCode::CREATED, Json(serde_json::json!({ "id": id }))).into_response()
        }
        Err(e) => bad(e),
    }
}

async fn plan_update(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>, Json(v): Json<Value>) -> Response {
    let res = (|| -> Result<()> {
        let old = find(&rt, &PLAN_ENTRIES, &id)?.ok_or_else(|| anyhow!("položka plánu neexistuje"))?;
        // chybějící pole zůstanou, jak byla (formulář posílá vše, API jen změny)
        let mut f = F::new();
        for k in ["date", "text", "status", "feeling", "activity_id"] {
            f.insert(k.into(), col_str(&old, k).first().cloned().unwrap_or_default());
        }
        f.insert("rpe".into(), col_f64(&old, "rpe").first().copied().flatten().map(|r| r.to_string()).unwrap_or_default());
        f.extend(fields(&v));
        rt.store.upsert(&PLAN_ENTRIES, plan_update_row(&old, &f)?)?;
        Ok(())
    })();
    match res {
        Ok(()) => {
            audit("plan-upraven", &id);
            Json(serde_json::json!({ "id": id })).into_response()
        }
        Err(e) => bad(e),
    }
}

async fn plan_delete(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    match delete_manual(&rt, &PLAN_ENTRIES, &id) {
        Ok(()) => {
            audit("data-smazano", &format!("plan_entries {id}"));
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => bad(e),
    }
}

async fn block_create(State(rt): State<Arc<Runtime>>, Json(v): Json<Value>) -> Response {
    let f = fields(&v);
    match block_row(&f).and_then(|row| rt.store.upsert(&CALENDAR_BLOCKS, row)) {
        Ok(_) => {
            audit("blokace-zapsana", f.get("start_date").map(String::as_str).unwrap_or(""));
            StatusCode::CREATED.into_response()
        }
        Err(e) => bad(e),
    }
}

async fn block_delete(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    let res = (|| -> Result<()> {
        let row = find(&rt, &CALENDAR_BLOCKS, &id)?.ok_or_else(|| anyhow!("blokace neexistuje"))?;
        if col_str(&row, "source").first().map(String::as_str) != Some(SOURCE_MANUAL) {
            bail!("smazat jde jen ručně zapsanou blokaci");
        }
        rt.store.delete_ids(&CALENDAR_BLOCKS, std::slice::from_ref(&id)).map(|_| ())
    })();
    match res {
        Ok(()) => {
            audit("data-smazano", &format!("calendar_blocks {id}"));
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => bad(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{tests::TempDir, Store};

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn mesic_po_tydnech() {
        let dir = TempDir::new("cal-api");
        let rt = Runtime::new(Store::open(&dir.0).unwrap(), vec![]).unwrap();
        let mut f = F::new();
        for (date, text) in [("2026-03-02", "10 km klus"), ("2026-03-04", "Volno"), ("2026-03-05", "8 km tempo")] {
            f.insert("date".into(), date.into());
            f.insert("text".into(), text.into());
            rt.store.upsert(&PLAN_ENTRIES, plan_row(&f).unwrap()).unwrap();
        }
        let b: F = [("start_date", "2026-03-10"), ("end_date", "2026-03-12"), ("kind", "vacation")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        rt.store.upsert(&CALENDAR_BLOCKS, block_row(&b).unwrap()).unwrap();

        // březen 2026 začíná v neděli: první týden od 23. 2., poslední do 5. 4.
        let m = build(&rt, d("2026-03-01"), d("2026-03-06")).unwrap();
        assert_eq!((m.month.as_str(), m.prev.as_str(), m.next.as_str()), ("2026-03", "2026-02", "2026-04"));
        assert_eq!(m.weeks.len(), 6);
        assert_eq!(m.weeks[0].days[0].date, "2026-02-23");
        assert!(!m.weeks[0].days[0].in_month && m.weeks[0].days[6].in_month);
        let w = &m.weeks[1];
        assert_eq!(w.week, "2026-W10");
        let states: Vec<&str> = w.days.iter().flat_map(|d| d.plans.iter().map(|p| p.state)).collect();
        assert_eq!(states, ["missed", "rest", "missed"], "minulé tréninky bez aktivity, volno se nepočítá");
        assert_eq!((w.planned, m.planned), (2, 2));
        assert!(w.days[0].plans[0].manual);
        assert_eq!(m.weeks[2].days[1].block.as_ref().map(|b| b.label), Some("dovolená"));
        assert!(m.weeks[2].days[4].block.is_none());
        assert_eq!(m.blocks.len(), 1);
        assert!(m.blocks[0].manual);
    }

    #[test]
    fn json_na_formular() {
        let f = fields(&serde_json::json!({ "date": "2026-03-01", "rpe": 7, "feeling": null, "x": true }));
        assert_eq!(f["date"], "2026-03-01");
        assert_eq!(f["rpe"], "7");
        assert_eq!(f["feeling"], "");
        assert_eq!(f["x"], "true");
        assert!(fields(&serde_json::json!([1, 2])).is_empty());
    }
}
