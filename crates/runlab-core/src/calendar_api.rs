//! JSON API kalendáře pro webovou aplikaci: měsíc po týdnech (plán proti skutečnosti, blokace,
//! závody) a zápis položek plánu a blokací. Zápisy používají stejné kontroly jako formuláře.
use crate::{
    activity_api::group,
    audit::audit,
    auth::may,
    calendar::{
        act_kind, add_months, block_row, load_acts, load_blocks, load_plans, load_races, month_start, pair, plan_kind, Plan, BLOCK_KINDS,
    },
    manual::{delete_manual, find, plan_row, plan_update_row, race_row, F, PLAN_STATUS},
    runtime::Runtime,
    jobs::Event,
    schema::{CALENDAR_BLOCKS, PLAN_ENTRIES, RACES, SOURCE_MANUAL, WORKOUTS, WORKOUT_STATUS},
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
        .route("/api/v1/zavody", get(races).post(race_create))
        .route("/api/v1/zavody/{id}", axum::routing::delete(race_delete))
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
    /// Jen u tréninků v příštích dvou týdnech, když runlab zná kalendář Garminu: je ten den něco v hodinkách?
    pub in_watch: Option<bool>,
    /// Trénink z kalendáře Garminu přiřazený k této položce (#127); v `Day::watch` pak už není.
    pub watch: Option<WatchItem>,
    /// Spárovaná aktivita (#127); v `Day::acts` pak už není.
    pub act: Option<ActItem>,
    /// Trénink převedený z textu plánu (#29): kroky, nebo důvod, proč jde ke kontrole.
    pub workout: Option<WorkoutPreview>,
}

/// Náhled strukturovaného tréninku k položce plánu (tabulka `workouts`).
#[derive(Serialize, Debug, Clone)]
pub struct WorkoutPreview {
    pub name: String,
    /// `ok` | `review`
    pub status: String,
    pub reason: Option<String>,
    pub lines: Vec<String>,
    /// Odhad vzdálenosti v km (časové úseky bez tempa volným tempem, #33).
    pub km: Option<f64>,
    /// Odhad trvání v minutách (úseky na vzdálenost bez tempa volným tempem, včetně pauz).
    pub min: Option<f64>,
    /// Odeslání do hodinek (#106): `pending` (nasucho, co by se stalo), `sent`, `failed`.
    pub push: Option<PushState>,
}

#[derive(Serialize, Debug, Clone)]
pub struct PushState {
    pub state: String,
    pub note: Option<String>,
    pub at: Option<String>,
}

/// Tréninky k položkám plánu podle `plan_entry_id`.
pub(crate) fn load_workouts(rt: &Runtime, easy: f64) -> Result<HashMap<String, WorkoutPreview>> {
    let Some(df) = rt.store.read(&WORKOUTS)? else { return Ok(HashMap::new()) };
    let mut pushed: HashMap<String, PushState> = HashMap::new();
    if let Some(ws) = rt.store.read(&WORKOUT_STATUS)? {
        let (wid, state, err, at) = (col_str(&ws, "workout_id"), col_str(&ws, "state"), col_str(&ws, "error"), col_str(&ws, "sent_at"));
        for i in 0..ws.height() {
            if ["pending", "sent", "failed"].contains(&state[i].as_str()) {
                let opt = |s: &String| (!s.is_empty()).then(|| s.clone());
                pushed.insert(wid[i].clone(), PushState { state: state[i].clone(), note: opt(&err[i]), at: opt(&at[i]) });
            }
        }
    }
    let (id, plan, name, steps, status, reason) =
        (col_str(&df, "id"), col_str(&df, "plan_entry_id"), col_str(&df, "name"), col_str(&df, "steps_json"), col_str(&df, "status"), col_str(&df, "reason"));
    let mut out = HashMap::new();
    for i in 0..df.height() {
        if plan[i].is_empty() {
            continue;
        }
        let w = serde_json::from_str::<Vec<crate::workout::Step>>(&steps[i])
            .ok()
            .map(|steps| crate::workout::Workout { name: name[i].clone(), steps });
        let ok = status[i] == "ok" && w.as_ref().is_some_and(|w| !w.steps.is_empty());
        out.insert(
            plan[i].clone(),
            WorkoutPreview {
                name: name[i].clone(),
                status: if ok { "ok".into() } else { "review".into() },
                reason: (!ok).then(|| if reason[i].is_empty() { "trénink nejde převést".to_string() } else { reason[i].clone() }),
                lines: w.as_ref().filter(|_| ok).map(|w| w.lines()).unwrap_or_default(),
                km: w.as_ref().filter(|_| ok).map(|w| (w.est_meters_at(easy) / 100.0).round() / 10.0).filter(|k| *k > 0.0),
                min: w.as_ref().filter(|_| ok).map(|w| (w.est_seconds(easy) / 60.0).round()).filter(|m| *m > 0.0),
                push: pushed.remove(&id[i]),
            },
        );
    }
    Ok(out)
}

/// Trénink naplánovaný v kalendáři Garminu (do hodinek se dostane při synchronizaci).
#[derive(Serialize, Debug, Clone)]
pub struct WatchItem {
    pub name: String,
    pub sport: Option<String>,
}

#[derive(Serialize, Debug, Clone)]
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
    /// Aktivity bez položky plánu (spárované jsou v `PlanItem::act`).
    pub acts: Vec<ActItem>,
    /// Tréninky v hodinkách bez položky plánu (přiřazené jsou v `PlanItem::watch`).
    pub watch: Vec<WatchItem>,
}

#[derive(Serialize, Debug)]
pub struct Week {
    pub week: String,
    pub days: Vec<Day>,
    /// Běžecké km.
    pub km: f64,
    /// Plánované km (odhad z převedených tréninků, #33).
    pub plan_km: f64,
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
    /// Volné tempo, ze kterého se odhadují km a minuty tréninků (#33).
    pub easy_pace: crate::easy_pace::EasyPace,
    /// Souhrn měsíce (jen dny v měsíci): běžecké km, splněné a plánované tréninky.
    pub km: f64,
    pub planned: usize,
    pub done: usize,
    /// Runlab má načtený kalendář Garminu (modul garmin-bridge, job `kalendar`).
    pub watch_synced: bool,
}

/// Na kolik dní dopředu hlídat, že je naplánovaný trénink i v hodinkách (dál to ještě nebývá).
const WATCH_HORIZON: i64 = 14;

/// Trénink z kalendáře Garminu: (datum, název, sport).
type Watch = (String, String, Option<String>);

/// Tréninky z kalendáře Garminu v rozsahu. `None` = kalendář ještě nenačtený.
fn load_watch(rt: &Runtime, from: &str, to: &str) -> Result<Option<Vec<Watch>>> {
    let Some(df) = rt.store.read(&WORKOUT_STATUS)? else { return Ok(None) };
    let df = df
        .lazy()
        .filter(col("state").eq(lit("scheduled")).and(col("date").gt_eq(lit(from))).and(col("date").lt_eq(lit(to))))
        .collect()?;
    let (date, name, sport) = (col_str(&df, "date"), col_str(&df, "name"), col_str(&df, "sport"));
    let mut out: Vec<_> = (0..df.height())
        .map(|i| {
            let n = if name[i].is_empty() { "Trénink".to_string() } else { name[i].clone() };
            (date[i].clone(), n, Some(sport[i].clone()).filter(|s| !s.is_empty()))
        })
        .collect();
    out.sort();
    Ok(Some(out))
}

/// Přiřazení tréninků z hodinek k položkám plánu téhož dne (index do `watch` pro každou položku):
/// nejdřív podle druhu (běh k běhu), pak tréninky bez známého sportu; volno ani jiný sport nic nedostane.
fn assign_watch(plans: &[&Plan], watch: &[Option<WatchItem>]) -> Vec<Option<usize>> {
    let mut used = vec![false; watch.len()];
    let kinds: Vec<&str> = plans.iter().map(|p| plan_kind(&p.text)).collect();
    let mut out = vec![None; plans.len()];
    let sport = |w: &Option<WatchItem>| w.as_ref().and_then(|w| w.sport.as_deref()).map(act_kind);
    // 1) shodný druh
    for (pi, k) in kinds.iter().enumerate() {
        if *k == "rest" {
            continue;
        }
        if let Some(wi) = (0..watch.len()).find(|&wi| !used[wi] && sport(&watch[wi]) == Some(*k)) {
            used[wi] = true;
            out[pi] = Some(wi);
        }
    }
    // 2) trénink v hodinkách bez známého sportu dostane první položku bez přiřazení
    for (pi, k) in kinds.iter().enumerate() {
        if *k == "rest" || out[pi].is_some() {
            continue;
        }
        if let Some(wi) = (0..watch.len()).find(|&wi| !used[wi] && matches!(sport(&watch[wi]), None | Some("other"))) {
            used[wi] = true;
            out[pi] = Some(wi);
        }
    }
    out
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
    let watch = load_watch(rt, &from, &to)?;
    let watch_synced = watch.is_some();
    let watch = watch.unwrap_or_default();
    let easy = crate::easy_pace::estimate(rt, today);
    let workouts = load_workouts(rt, easy.sec_per_km)?;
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
        let mut w = Week { week: format!("{}-W{:02}", iso.year(), iso.week()), days: vec![], km: 0.0, plan_km: 0.0, planned: 0, done: 0 };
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
                watch: vec![],
            };
            let mut day_watch: Vec<Option<WatchItem>> =
                watch.iter().filter(|w| w.0 == ds).map(|w| Some(WatchItem { name: w.1.clone(), sport: w.2.clone() })).collect();
            let day_plans: Vec<&Plan> = plans.iter().filter(|p| p.date == ds).collect();
            let assigned = assign_watch(&day_plans, &day_watch);
            let day_acts: HashMap<&String, ActItem> = acts
                .iter()
                .filter(|a| a.date == ds)
                .map(|a| {
                    (&a.id, ActItem { id: a.id.clone(), name: a.name.clone(), group: group(&a.typ), typ: a.typ.clone(), km: a.km, paired: paired.contains_key(&a.id) })
                })
                .collect();
            for (pi, p) in day_plans.iter().enumerate() {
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
                    w.plan_km += workouts.get(&p.id).and_then(|x| x.km).unwrap_or(0.0);
                    w.planned += 1;
                    m_plan += in_month as usize;
                }
                if state == "done" {
                    w.done += 1;
                    m_done += in_month as usize;
                }
                let (rpe, feeling, manual) = extra.get(&p.id).cloned().unwrap_or((None, None, false));
                let pw = assigned[pi].and_then(|wi| day_watch[wi].take());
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
                    in_watch: (watch_synced && state == "planned" && d <= today + Duration::days(WATCH_HORIZON))
                        .then_some(pw.is_some() || day_watch.iter().any(Option::is_some)),
                    watch: pw,
                    act: pa.and_then(|(a, _)| day_acts.get(a).cloned()),
                    workout: workouts.get(&p.id).cloned(),
                });
            }
            day.watch = day_watch.into_iter().flatten().collect();
            for a in acts.iter().filter(|a| a.date == ds) {
                if act_kind(&a.typ) == "running" {
                    let k = a.km.unwrap_or(0.0);
                    w.km += k;
                    if in_month {
                        m_km += k;
                    }
                }
                if !day.plans.iter().any(|p| p.act.as_ref().is_some_and(|x| x.id == a.id)) {
                    day.acts.push(day_acts[&a.id].clone());
                }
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
        easy_pace: easy,
        km: m_km,
        planned: m_plan,
        done: m_done,
        watch_synced,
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
            rt.publish(Event::PlanChanged { source: SOURCE_MANUAL.into() });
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
            rt.publish(Event::PlanChanged { source: SOURCE_MANUAL.into() });
            Json(serde_json::json!({ "id": id })).into_response()
        }
        Err(e) => bad(e),
    }
}

async fn plan_delete(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    match delete_manual(&rt, &PLAN_ENTRIES, &id) {
        Ok(()) => {
            audit("data-smazano", &format!("plan_entries {id}"));
            rt.publish(Event::PlanChanged { source: SOURCE_MANUAL.into() });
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

// ---------- závody ----------

#[derive(Serialize, Debug, PartialEq)]
pub struct Race {
    pub id: String,
    pub date: String,
    pub name: String,
    pub distance_m: Option<f64>,
    pub goal_s: Option<f64>,
    pub note: String,
    pub source: String,
    pub manual: bool,
    /// dní do závodu; u proběhlých záporně
    pub days: Option<i64>,
}

#[derive(Serialize)]
pub struct Races {
    pub upcoming: Vec<Race>,
    pub past: Vec<Race>,
    pub can_write: bool,
}

/// Závody rozdělené na nadcházející (od nejbližšího) a proběhlé (od posledního).
pub fn races_list(rt: &Runtime, today: NaiveDate) -> Result<Races> {
    let mut all = vec![];
    if let Some(df) = crate::calendar::races(rt)? {
        let (id, date, name, note, src) = (col_str(&df, "id"), col_str(&df, "date"), col_str(&df, "name"), col_str(&df, "note"), col_str(&df, "source"));
        let (dist, goal) = (col_f64(&df, "distance_m"), col_f64(&df, "goal_time_s"));
        for i in 0..df.height() {
            let d = NaiveDate::parse_from_str(date[i].get(..10).unwrap_or(""), "%Y-%m-%d").ok();
            all.push(Race {
                id: id[i].clone(),
                date: date[i].clone(),
                name: name[i].clone(),
                distance_m: dist[i],
                goal_s: goal[i],
                note: note[i].clone(),
                manual: src[i] == SOURCE_MANUAL,
                source: src[i].clone(),
                days: d.map(|d| (d - today).num_days()),
            });
        }
    }
    all.sort_by(|a, b| a.date.cmp(&b.date).then(a.name.cmp(&b.name)));
    let (upcoming, mut past): (Vec<Race>, Vec<Race>) = all.into_iter().partition(|r| r.days.is_some_and(|d| d >= 0));
    past.reverse();
    Ok(Races { upcoming, past, can_write: may("plan:write") })
}

async fn races(State(rt): State<Arc<Runtime>>) -> Response {
    match races_list(&rt, Local::now().date_naive()) {
        Ok(r) => Json(r).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

async fn race_create(State(rt): State<Arc<Runtime>>, Json(v): Json<Value>) -> Response {
    let f = fields(&v);
    match race_row(&f).and_then(|row| {
        let id = col_str(&row, "id").into_iter().next().unwrap_or_default();
        let date = col_str(&row, "date").into_iter().next().unwrap_or_default();
        if let Some((name, src)) = race_on(&rt, &date)? {
            anyhow::bail!("Na {date} už je závod „{name}“ ({}). Druhý závod ve stejný den runlab nepřidá.", source_label(&rt, &src));
        }
        rt.store.upsert(&RACES, row).map(|_| id)
    }) {
        Ok(id) => {
            audit("zavod-zapsan", f.get("name").map(|s| s.trim()).unwrap_or(""));
            (StatusCode::CREATED, Json(serde_json::json!({ "id": id }))).into_response()
        }
        Err(e) => bad(e),
    }
}

/// Závod v daný den z kteréhokoli zdroje (název, zdroj).
fn race_on(rt: &Runtime, date: &str) -> Result<Option<(String, String)>> {
    let Some(df) = rt.store.read(&RACES)? else { return Ok(None) };
    let (d, n, s) = (col_str(&df, "date"), col_str(&df, "name"), col_str(&df, "source"));
    Ok((0..df.height()).find(|i| d[*i].get(..10) == Some(date)).map(|i| (n[i].clone(), s[i].clone())))
}

fn source_label(rt: &Runtime, src: &str) -> String {
    if src == SOURCE_MANUAL {
        return "zapsaný ručně".into();
    }
    rt.modules().iter().map(|m| m.manifest()).find(|m| m.id == src).map(|m| format!("zdroj {}", m.name)).unwrap_or_else(|| format!("zdroj {src}"))
}

async fn race_delete(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    match delete_manual(&rt, &RACES, &id) {
        Ok(()) => {
            audit("data-smazano", &format!("races {id}"));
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
    fn zavody_nadchazejici_a_probehle() {
        let dir = TempDir::new("cal-races");
        let rt = Runtime::new(Store::open(&dir.0).unwrap(), vec![]).unwrap();
        for (date, name, km) in [("2026-05-10", "Jarní 10", "10"), ("2026-03-01", "Zimní", ""), ("2026-09-20", "Půlmaraton", "21,1")] {
            let f: F = [("date", date), ("name", name), ("distance_km", km), ("goal_time", "1:40:00")]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            rt.store.upsert(&RACES, race_row(&f).unwrap()).unwrap();
        }
        let r = races_list(&rt, d("2026-05-10")).unwrap();
        let names = |v: &[Race]| v.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&r.upcoming), ["Jarní 10", "Půlmaraton"], "závod v den D je ještě nadcházející");
        assert_eq!(names(&r.past), ["Zimní"]);
        assert_eq!((r.upcoming[0].days, r.past[0].days), (Some(0), Some(-70)));
        assert_eq!(r.upcoming[1].distance_m, Some(21100.0));
        assert_eq!(r.past[0].distance_m, None);
        assert!(r.upcoming[0].manual);
    }

    #[test]
    fn zavod_jednou_za_den() {
        let dir = TempDir::new("cal-race-dup");
        let rt = Runtime::new(Store::open(&dir.0).unwrap(), vec![]).unwrap();
        let df = df!("id" => ["garmin-bridge:1", "sheet:x", "manual:y"], "athlete_id" => [1i64; 3],
            "source" => ["garmin-bridge", "sheet", "manual"], "date" => ["2027-04-04", "2027-04-04", "2027-05-01"],
            "name" => ["Půlmaraton (Garmin)", "Půlmaraton (tabulka)", "Desítka"])
        .unwrap();
        rt.store.upsert(&RACES, df.clone()).unwrap();
        let trust: Vec<String> = ["garmin-bridge", "sheet", "manual"].map(String::from).into();
        let d = crate::calendar::dedupe_races(&df, &trust).unwrap();
        assert_eq!(col_str(&d, "name"), ["Půlmaraton (Garmin)", "Desítka"]);
        let trust: Vec<String> = ["sheet", "garmin-bridge"].map(String::from).into();
        assert_eq!(col_str(&crate::calendar::dedupe_races(&df, &trust).unwrap(), "name")[0], "Půlmaraton (tabulka)");
        // ruční závod ve stejný den se odmítne
        assert_eq!(race_on(&rt, "2027-04-04").unwrap().map(|x| x.1), Some("garmin-bridge".to_string()));
        assert!(race_on(&rt, "2027-04-05").unwrap().is_none());
        assert_eq!(source_label(&rt, "manual"), "zapsaný ručně");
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
        assert!(!m.watch_synced && m.weeks[1].days[0].plans[0].in_watch.is_none(), "kalendář Garminu nenačtený");

        // kalendář Garminu: 5. 3. je v hodinkách, 2. 3. ne; 20. 3. je mimo dva týdny dopředu
        f.insert("date".into(), "2026-03-20".into());
        rt.store.upsert(&PLAN_ENTRIES, plan_row(&f).unwrap()).unwrap();
        let ws = df!("athlete_id" => [crate::schema::DEFAULT_ATHLETE], "workout_id" => ["garmin-cal:1"], "target" => ["garmin"],
            "date" => ["2026-03-05"], "state" => ["scheduled"], "name" => ["Tempo"]).unwrap();
        rt.store.upsert(&WORKOUT_STATUS, ws).unwrap();
        let m = build(&rt, d("2026-03-01"), d("2026-03-01")).unwrap();
        assert!(m.watch_synced);
        let w = &m.weeks[1];
        assert!(w.days[3].watch.is_empty(), "trénink v hodinkách je u plánu, ne samostatně");
        assert_eq!(w.days[3].plans[0].watch.as_ref().map(|x| x.name.as_str()), Some("Tempo"));
        assert_eq!(w.days[0].plans[0].in_watch, Some(false));
        assert_eq!(w.days[3].plans[0].in_watch, Some(true));
        assert_eq!(w.days[2].plans[0].in_watch, None, "volno se nehlídá");
        assert_eq!(m.weeks[3].days[4].plans[0].in_watch, None, "za víc než dva týdny se nehlídá");

        // aktivita ke stejnému dni se spáruje a je jen u plánu; aktivita bez plánu zůstane samostatně
        let acts = df!("id" => ["a:1", "a:2"], "athlete_id" => [crate::schema::DEFAULT_ATHLETE; 2], "source" => ["a", "a"],
            "date" => ["2026-03-02", "2026-03-03"], "start" => ["2026-03-02T07:00:00", "2026-03-03T07:00:00"],
            "name" => ["Ranní běh", "Kolo"], "type" => ["running", "cycling"], "distance_m" => [10_200.0, 30_000.0]).unwrap();
        rt.store.upsert(&crate::schema::ACTIVITIES, acts).unwrap();
        let m = build(&rt, d("2026-03-01"), d("2026-03-06")).unwrap();
        let w = &m.weeks[1];
        let p = &w.days[0].plans[0];
        assert_eq!((p.state, p.act.as_ref().map(|a| a.km)), ("done", Some(Some(10.2))));
        assert!(w.days[0].acts.is_empty(), "spárovaná aktivita není dvakrát");
        assert_eq!(w.days[1].acts.len(), 1);
        assert_eq!(w.km, 10.2, "km týdne se počítají dál");

        // převedený trénink (#29): náhled kroků u plánu, nepřevedený s důvodem
        let (p1, p2) = (w.days[3].plans[0].id.clone(), w.days[0].plans[0].id.clone());
        let steps = r#"[{"kind":"interval","end":"distance","meters":8000.0,"pace_fast":330,"pace_slow":330}]"#;
        let wo = df!("id" => ["x:1", "x:2"], "athlete_id" => [crate::schema::DEFAULT_ATHLETE; 2], "source" => ["x"; 2],
            "plan_entry_id" => [p1.as_str(), p2.as_str()], "name" => ["Tempo 8 km", ""], "steps_json" => [steps, "[]"],
            "status" => ["ok", "review"], "reason" => ["", "nerozumím části «klus»"]).unwrap();
        rt.store.upsert(&WORKOUTS, wo).unwrap();
        let m = build(&rt, d("2026-03-01"), d("2026-03-06")).unwrap();
        let w = &m.weeks[1];
        let x = w.days[3].plans[0].workout.as_ref().unwrap();
        assert_eq!((x.status.as_str(), x.lines.clone(), x.km), ("ok", vec!["úsek 8 km @5:30".to_string()], Some(8.0)));
        let y = w.days[0].plans[0].workout.as_ref().unwrap();
        assert_eq!((y.status.as_str(), y.reason.as_deref()), ("review", Some("nerozumím části «klus»")));
        assert!(w.days[2].plans[0].workout.is_none());
        assert!(x.push.is_none());
        let ws = df!("athlete_id" => [crate::schema::DEFAULT_ATHLETE], "workout_id" => ["x:1"], "target" => ["garmin"],
            "date" => ["2026-03-05"], "state" => ["pending"], "error" => ["nasucho: vytvořit"]).unwrap();
        rt.store.upsert(&WORKOUT_STATUS, ws).unwrap();
        let m = build(&rt, d("2026-03-01"), d("2026-03-06")).unwrap();
        let p = m.weeks[1].days[3].plans[0].workout.as_ref().unwrap().push.as_ref().unwrap();
        assert_eq!((p.state.as_str(), p.note.as_deref()), ("pending", Some("nasucho: vytvořit")));
    }

    #[test]
    fn hodinky_k_planu() {
        let plan = |t: &str| Plan { text: t.into(), ..Default::default() };
        let wi = |n: &str, s: Option<&str>| Some(WatchItem { name: n.into(), sport: s.map(Into::into) });
        let (beh, sila, volno) = (plan("8 km klus"), plan("posilování"), plan("Volno"));
        let w = [wi("Síla", Some("strength_training")), wi("Běh", Some("running"))];
        assert_eq!(assign_watch(&[&beh, &sila], &w), [Some(1), Some(0)], "podle druhu");
        assert_eq!(assign_watch(&[&beh], &[wi("Trénink", None)]), [Some(0)], "sport neznámý");
        assert_eq!(assign_watch(&[&beh, &sila], &[wi("Kolo", Some("cycling"))]), [None, None], "jiný sport = samostatně");
        assert_eq!(assign_watch(&[&volno], &[wi("Běh", Some("running"))]), [None]);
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

