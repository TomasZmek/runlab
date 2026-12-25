//! Modul `sheet`: import Google tabulky od trenérky (#19, formát docs/sheet-format.md).
//!
//! Tabulku čte n8n (existující Google credential) a posílá ji na `POST /m/sheet/import`
//! s API tokenem `sheet:write`. Modul nikam sám nepřistupuje. Tělo je buď
//! `{"sheets": [{"name": "…", "values": [[…]]}]}`, nebo rovnou odpověď Google Sheets API
//! `values:batchGet` (`{"valueRanges": [{"range": "'List'!A1:Z", "values": [[…]]}]}`).
//!
//! Každý typ listu se synchronizuje celý: co z tabulky zmizí, zmizí i z runlabu (jen záznamy
//! se zdrojem `sheet`). U plánu zůstávají úpravy z runlabu (vazba na aktivitu, stav, RPE, pocity),
//! pokud tabulka v daném poli nic neříká.
pub mod parse;

use anyhow::{Context, Result};
use axum::{
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use chrono::{Local, NaiveDate};
use parse::{Grid, Note};
use polars::prelude::*;
use runlab_core::{
    audit::audit,
    jobs::Event,
    module::{Capability, ConfigField, Manifest, Module, NavEntry},
    runtime::Runtime,
    schema::{record_id, Table, CALENDAR_BLOCKS, DEFAULT_ATHLETE, EXPENSES, PLAN_ENTRIES, PROFILE, RACES},
    web::{col_f64, col_str},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::Arc};

pub const ID: &str = "sheet";
/// Zdroj záznamů (= id modulu).
pub const SOURCE: &str = ID;
const MAX_BODY: usize = 20 * 1024 * 1024;

static MANIFEST: Manifest = Manifest {
    id: ID,
    name: "Tabulka trenérky",
    description: "Plán, tempa z dotazníku, závody, blokace a platby z Google tabulky. Data posílá n8n na /m/sheet/import (token sheet:write).",
    version: 1,
    capabilities: &[Capability::PlanSource],
    config: &[ConfigField {
        key: "races",
        label: "Závody z listu Poznámky (ano / ne; závody se jinak berou z Garmin Connect)",
        env: "SHEET_RACES",
        secret: false,
        required: false,
        default: Some("ne"),
    }],
    permissions: &["sheet:read", "sheet:write"],
    nav: &[NavEntry { label: "Tabulka", path: "" }],
    default_enabled: true,
};

pub struct Sheet;

#[derive(Deserialize, Default)]
pub struct Body {
    #[serde(default)]
    pub sheets: Vec<SheetIn>,
    #[serde(default, rename = "valueRanges")]
    pub value_ranges: Vec<RangeIn>,
}

#[derive(Deserialize)]
pub struct SheetIn {
    pub name: String,
    #[serde(default)]
    pub values: Vec<Vec<Value>>,
}

#[derive(Deserialize)]
pub struct RangeIn {
    pub range: String,
    #[serde(default)]
    pub values: Vec<Vec<Value>>,
}

/// Název listu z rozsahu `'Tréninkový plán 2026'!A1:Z1000`.
pub fn range_sheet_name(range: &str) -> String {
    let name = range.rsplit_once('!').map_or(range, |(n, _)| n);
    let name = name.strip_prefix('\'').and_then(|n| n.strip_suffix('\'')).unwrap_or(name);
    name.replace("''", "'")
}

fn grid(values: &[Vec<Value>]) -> Grid {
    values
        .iter()
        .map(|row| {
            row.iter()
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                })
                .collect()
        })
        .collect()
}

impl Body {
    pub fn into_sheets(self) -> Vec<(String, Grid)> {
        let mut out: Vec<(String, Grid)> = self.sheets.into_iter().map(|s| (s.name, grid(&s.values))).collect();
        out.extend(self.value_ranges.into_iter().map(|r| (range_sheet_name(&r.range), grid(&r.values))));
        out
    }
}

/// Výsledek importu (vrací se n8n a ukazuje na stránce modulu).
#[derive(Serialize, Deserialize, Default, Debug, Clone)]
pub struct Report {
    pub at: String,
    pub plan: usize,
    pub plan_removed: usize,
    pub profile_changed: usize,
    pub races: usize,
    pub blocks: usize,
    pub expenses: usize,
    pub removed: usize,
    pub skipped_rows: usize,
    pub ignored_sheets: Vec<String>,
}

fn ids_of(rt: &Runtime, t: &Table) -> Result<Vec<String>> {
    let Some(df) = rt.store.read(t)? else { return Ok(vec![]) };
    let df = df.lazy().filter(col("source").eq(lit(SOURCE))).collect()?;
    Ok(col_str(&df, "id"))
}

/// Zapíše záznamy a smaže záznamy zdroje `sheet`, které v novém importu nejsou (a `keep` je pustí).
fn sync(rt: &Runtime, t: &Table, df: DataFrame, keep: impl Fn(&str) -> bool) -> Result<usize> {
    let new: std::collections::HashSet<String> = col_str(&df, "id").into_iter().collect();
    let gone: Vec<String> = ids_of(rt, t)?.into_iter().filter(|id| !new.contains(id) && !keep(id)).collect();
    if df.height() > 0 {
        rt.store.upsert(t, df)?;
    }
    if !gone.is_empty() {
        rt.store.delete_ids(t, &gone)?;
    }
    Ok(gone.len())
}

/// Dosavadní plán ze zdroje `sheet`: id → (stav, rpe, pocity, aktivita).
type Existing = BTreeMap<String, (String, Option<f64>, String, String)>;

fn existing_plan(rt: &Runtime) -> Result<Existing> {
    let Some(df) = rt.store.read(&PLAN_ENTRIES)? else { return Ok(BTreeMap::new()) };
    let df = df.lazy().filter(col("source").eq(lit(SOURCE))).collect()?;
    let (id, st, rpe, fe, act) = (col_str(&df, "id"), col_str(&df, "status"), col_f64(&df, "rpe"), col_str(&df, "feeling"), col_str(&df, "activity_id"));
    Ok((0..df.height()).map(|i| (id[i].clone(), (st[i].clone(), rpe[i], fe[i].clone(), act[i].clone()))).collect())
}

fn opt(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_string())
}

/// Řádky plánu se sloučením s úpravami z runlabu.
pub fn plan_df(days: &[parse::PlanDay], old: &Existing) -> Result<DataFrame> {
    let (mut ids, mut ext, mut date, mut text, mut status, mut rpe, mut feel, mut act) =
        (vec![], vec![], vec![], vec![], vec![], vec![], vec![], vec![]);
    for d in days {
        // id i external_id podle dne v tabulce, aby přesun nezměnil identitu záznamu (#22)
        let e = d.original.to_string();
        let id = record_id(SOURCE, &e);
        let prev = old.get(&id);
        let sheet_feel = [d.comment.clone(), if d.actual.is_empty() { String::new() } else { format!("Skutečnost: {}", d.actual) }]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let st = if !d.actual.is_empty() && !parse::is_move(&d.actual) {
            "done".to_string()
        } else {
            prev.map(|p| p.0.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| "planned".into())
        };
        ids.push(id);
        ext.push(e);
        date.push(d.date.to_string());
        text.push(d.text.clone());
        status.push(st);
        rpe.push(d.rpe.or(prev.and_then(|p| p.1)));
        feel.push(opt(&sheet_feel).or_else(|| prev.and_then(|p| opt(&p.2))));
        act.push(prev.and_then(|p| opt(&p.3)));
    }
    let n = ids.len();
    Ok(df!(
        "id" => ids, "athlete_id" => vec![DEFAULT_ATHLETE; n], "source" => vec![SOURCE; n], "external_id" => ext,
        "date" => date, "text" => text, "status" => status, "rpe" => rpe, "feeling" => feel, "activity_id" => act
    )?)
}

/// Položky profilu, které se změnily (nová řádka s `valid_from = today`, historie zůstává).
fn profile_df(rt: &Runtime, items: &BTreeMap<String, Value>, today: NaiveDate) -> Result<DataFrame> {
    let mut latest: BTreeMap<String, (String, String)> = BTreeMap::new();
    if let Some(df) = rt.store.read(&PROFILE)? {
        let df = df.lazy().filter(col("source").eq(lit(SOURCE))).collect()?;
        let (k, vf, v) = (col_str(&df, "key"), col_str(&df, "valid_from"), col_str(&df, "value_json"));
        for i in 0..df.height() {
            if latest.get(&k[i]).is_none_or(|(d, _)| vf[i] >= *d) {
                latest.insert(k[i].clone(), (vf[i].clone(), v[i].clone()));
            }
        }
    }
    let (mut keys, mut vals) = (vec![], vec![]);
    for (k, v) in items {
        let s = v.to_string();
        if latest.get(k).is_none_or(|(_, old)| *old != s) {
            keys.push(k.clone());
            vals.push(s);
        }
    }
    let n = keys.len();
    Ok(df!(
        "athlete_id" => vec![DEFAULT_ATHLETE; n], "source" => vec![SOURCE; n], "key" => keys,
        "valid_from" => vec![today.to_string(); n], "value_json" => vals
    )?)
}

fn notes_dfs(notes: &[Note]) -> Result<(DataFrame, DataFrame)> {
    let (mut r_id, mut r_ext, mut r_date, mut r_name, mut r_dist, mut r_goal, mut r_note) = (vec![], vec![], vec![], vec![], vec![], vec![], vec![]);
    let (mut b_id, mut b_ext, mut b_s, mut b_e, mut b_kind, mut b_note) = (vec![], vec![], vec![], vec![], vec![], vec![]);
    for n in notes {
        match n {
            Note::Race { date, name, distance_m, goal_time_s, note } => {
                let e = format!("zavod:{date}:{}", parse::slug(name));
                if r_ext.contains(&e) {
                    continue;
                }
                r_id.push(record_id(SOURCE, &e));
                r_ext.push(e);
                r_date.push(date.to_string());
                r_name.push(name.clone());
                r_dist.push(*distance_m);
                r_goal.push(*goal_time_s);
                r_note.push(opt(note));
            }
            Note::Block { start, end, kind, note } => {
                let e = format!("blokace:{start}:{end}:{kind}");
                if b_ext.contains(&e) {
                    continue;
                }
                b_id.push(record_id(SOURCE, &e));
                b_ext.push(e);
                b_s.push(start.to_string());
                b_e.push(end.to_string());
                b_kind.push(*kind);
                b_note.push(opt(note));
            }
        }
    }
    let (rn, bn) = (r_id.len(), b_id.len());
    Ok((
        df!("id" => r_id, "athlete_id" => vec![DEFAULT_ATHLETE; rn], "source" => vec![SOURCE; rn], "external_id" => r_ext,
            "date" => r_date, "name" => r_name, "distance_m" => r_dist, "goal_time_s" => r_goal, "note" => r_note)?,
        df!("id" => b_id, "athlete_id" => vec![DEFAULT_ATHLETE; bn], "source" => vec![SOURCE; bn], "external_id" => b_ext,
            "start_date" => b_s, "end_date" => b_e, "kind" => b_kind, "note" => b_note)?,
    ))
}

fn expenses_df(ex: &[parse::Expense]) -> Result<DataFrame> {
    let mut seen = std::collections::HashSet::new();
    let ex: Vec<&parse::Expense> = ex.iter().filter(|e| seen.insert((e.month.clone(), e.category))).collect();
    let n = ex.len();
    let ext: Vec<String> = ex.iter().map(|e| format!("{}:{}", e.month, e.category)).collect();
    Ok(df!(
        "id" => ext.iter().map(|e| record_id(SOURCE, e)).collect::<Vec<_>>(), "athlete_id" => vec![DEFAULT_ATHLETE; n],
        "source" => vec![SOURCE; n], "external_id" => ext.clone(),
        "date" => ex.iter().map(|e| format!("{}-01", e.month)).collect::<Vec<_>>(),
        "category" => ex.iter().map(|e| e.category).collect::<Vec<_>>(), "amount" => ex.iter().map(|e| e.amount).collect::<Vec<_>>(),
        "currency" => vec!["CZK"; n], "note" => ex.iter().map(|e| e.paid.then_some("zaplaceno")).collect::<Vec<_>>()
    )?)
}

/// Celý import: rozpozná listy podle názvu, převede je a zapíše.
pub fn import(rt: &Runtime, sheets: Vec<(String, Grid)>, today: NaiveDate) -> Result<Report> {
    let mut rep = Report { at: Local::now().format("%Y-%m-%d %H:%M").to_string(), ..Default::default() };
    let (mut days, mut years) = (vec![], vec![]);
    let (mut notes, mut expenses) = (None::<Vec<Note>>, None::<Vec<parse::Expense>>);
    let mut questionnaire = None;
    for (name, g) in &sheets {
        let n = parse::norm(name);
        if n.starts_with("treninkovy plan") {
            let (d, s) = parse::plan_sheet(name, g);
            if let Some(y) = parse::sheet_year(name) {
                years.push(y);
            }
            days.extend(d);
            rep.skipped_rows += s;
        } else if n.starts_with("dotaznik") {
            questionnaire = Some(parse::questionnaire(g));
        } else if n.starts_with("poznamky") {
            let (x, s) = parse::notes(g, today);
            notes.get_or_insert_with(Vec::new).extend(x);
            rep.skipped_rows += s;
        } else if n == "platby" {
            let (x, s) = parse::payments(g);
            expenses.get_or_insert_with(Vec::new).extend(x);
            rep.skipped_rows += s;
        } else {
            // Info, VÝŽIVA a cokoli dalšího se neukládá
            rep.ignored_sheets.push(name.clone());
        }
    }

    if !years.is_empty() {
        // stejný den ve dvou listech (týden přes Nový rok) → poslední vyhrává
        let mut by_date: BTreeMap<NaiveDate, parse::PlanDay> = BTreeMap::new();
        for d in days {
            by_date.insert(d.date, d);
        }
        let days: Vec<parse::PlanDay> = by_date.into_values().collect();
        let old = existing_plan(rt)?;
        let df = plan_df(&days, &old)?;
        rep.plan = df.height();
        // mazat jen v letech, jejichž listy přišly (starší roky v tabulce být nemusí)
        let (lo, hi) = (*years.iter().min().unwrap() - 1, *years.iter().max().unwrap());
        rep.plan_removed = sync(rt, &PLAN_ENTRIES, df, |id| {
            let date = id.strip_prefix(&format!("{SOURCE}:")).and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
            !date.is_some_and(|d| {
                let y = chrono::Datelike::year(&d);
                // týden přes Nový rok: prosinec předchozího roku patří k listu
                (y > lo || (y == lo && chrono::Datelike::month(&d) == 12)) && y <= hi
            })
        })?;
        rt.publish(Event::PlanChanged { source: SOURCE.into() });
    }
    if let Some(q) = questionnaire {
        let df = profile_df(rt, &q, today)?;
        rep.profile_changed = df.height();
        if df.height() > 0 {
            rt.store.upsert(&PROFILE, df)?;
        }
    }
    if let Some(n) = notes {
        let (races, blocks) = notes_dfs(&n)?;
        // závody jen na přání (#144): jediný zdroj jsou jinak závody v Garmin Connect
        let want = rt.config(ID).get("races").is_some_and(|v| matches!(v.trim().to_lowercase().as_str(), "ano" | "a" | "yes" | "true" | "1"));
        let races = if want { races } else { races.clear() };
        rep.races = races.height();
        rep.blocks = blocks.height();
        rep.removed += sync(rt, &RACES, races, |_| false)?;
        rep.removed += sync(rt, &CALENDAR_BLOCKS, blocks, |_| false)?;
    }
    if let Some(e) = expenses {
        let df = expenses_df(&e)?;
        rep.expenses = df.height();
        rep.removed += sync(rt, &EXPENSES, df, |_| false)?;
    }
    Ok(rep)
}

fn report_path(rt: &Runtime) -> std::path::PathBuf {
    rt.store.dir().join(format!("m_{ID}")).join("posledni-import.json")
}

fn save_report(rt: &Runtime, rep: &Report) -> Result<()> {
    let p = report_path(rt);
    std::fs::create_dir_all(p.parent().context("cesta")?)?;
    std::fs::write(&p, serde_json::to_vec_pretty(rep)?)?;
    Ok(())
}

async fn import_route(State(rt): State<Arc<Runtime>>, body: Result<Json<Body>, axum::extract::rejection::JsonRejection>) -> Response {
    let err = |s: StatusCode, m: String| (s, Json(json!({ "error": m }))).into_response();
    let Json(body) = match body {
        Ok(b) => b,
        Err(e) => return err(StatusCode::BAD_REQUEST, format!("tělo musí být JSON {{sheets}} nebo {{valueRanges}}: {e}")),
    };
    let sheets = body.into_sheets();
    if sheets.is_empty() {
        return err(StatusCode::BAD_REQUEST, "žádné listy (sheets ani valueRanges)".into());
    }
    match import(&rt, sheets, Local::now().date_naive()) {
        Ok(rep) => {
            let _ = save_report(&rt, &rep);
            audit(
                "sheet-import",
                &format!("plán {}, profil {}, závody {}, blokace {}, platby {}, smazáno {}", rep.plan, rep.profile_changed, rep.races, rep.blocks, rep.expenses, rep.plan_removed + rep.removed),
            );
            Json(rep).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

/// Poslední import pro webovou aplikaci (`GET /m/sheet/data`); `null`, když ještě žádný nebyl.
async fn data_route(State(rt): State<Arc<Runtime>>) -> Json<Option<Report>> {
    Json(std::fs::read(report_path(&rt)).ok().and_then(|v| serde_json::from_slice::<Report>(&v).ok()))
}

impl Module for Sheet {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn router(&self, rt: Arc<Runtime>) -> Option<Router> {
        Some(
            Router::new()
                .route("/import", post(import_route))
                .route("/data", get(data_route))
                .layer(DefaultBodyLimit::max(MAX_BODY))
                .with_state(rt),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runlab_core::store::Store;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn rt(name: &str) -> (Arc<Runtime>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("runlab-sheet-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rt = Runtime::with_env(Store::open(&dir).unwrap(), vec![Arc::new(Sheet)], Box::new(|_| None)).unwrap();
        (rt, dir)
    }

    fn body(v: Value) -> Vec<(String, Grid)> {
        serde_json::from_value::<Body>(v).unwrap().into_sheets()
    }

    #[test]
    fn nazev_listu_z_rozsahu() {
        assert_eq!(range_sheet_name("'Tréninkový plán 2026'!A1:Z1000"), "Tréninkový plán 2026");
        assert_eq!(range_sheet_name("Platby!A:Z"), "Platby");
        assert_eq!(range_sheet_name("'Jana''s'!A1"), "Jana's");
    }

    #[test]
    fn presun_v_importu() {
        let (rt, dir) = rt("presun");
        let v = json!({"valueRanges": [{"range": "'Tréninkový plán 2027'!A1:I20", "values": [
            ["Datum", "Týden", "Den", "Trénink - plán", "Trénink - skutečnost"],
            ["28/12 - 3/1", "1", "Pondělí", "Volný běh 10km"],
            ["", "", "Úterý", "Intervaly 6x1km", "přesun na čtvrtek"]
        ]}]});
        import(&rt, body(v), d(2026, 12, 22)).unwrap();
        let plan = rt.store.read(&PLAN_ENTRIES).unwrap().unwrap();
        let p = plan.lazy().filter(col("id").eq(lit("sheet:2026-12-29"))).collect().unwrap();
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(col_str(&p, "external_id"), vec!["2026-12-29"], "identita podle dne v tabulce");
        assert_eq!(col_str(&p, "date"), vec!["2026-12-31"], "běží se v cílový den");
        assert_eq!(col_str(&p, "status"), vec!["planned"], "přesun není hotovo");
    }

    #[test]
    fn cely_import() {
        let (rt, dir) = rt("import");
        rt.set_config(ID, &[("races".to_string(), "ano".to_string())].into()).unwrap();
        let today = d(2026, 12, 22);
        let v = json!({"valueRanges": [
            {"range": "'Tréninkový plán 2027'!A1:I20", "values": [
                ["Datum", "Týden", "Den", "Trénink - plán"],
                ["28/12 - 3/1", "1", "Pondělí", "Volný běh 10km", "", "", "", "", ""],
                ["", "", "Úterý", "Intervaly 6x1km"],
                ["", "", "Středa", "Volný běh 8km", "8 km za 45 min", "", "8", 5, "lehké"]
            ]},
            {"range": "'Dotazník klienta'!A1:Z50", "values": [["Jméno", "Syntetický", "", "", "", "", "", "T10", "5:10"]]},
            {"range": "Poznámky!A1:C10", "values": [["Půlmaraton Test", "18.4.2027", "čas: 1:52:00"], ["Dovolená", "1.-7.8.2027", ""]]},
            {"range": "Platby!A1:I10", "values": [["Rok", "Měsíc", "Měsíční plán"], ["2026", "Prosinec", "1500"]]},
            {"range": "Info!A1:B5", "values": [["RPE", "škála"]]}
        ]});
        let rep = import(&rt, body(v.clone()), today).unwrap();
        assert_eq!((rep.plan, rep.profile_changed, rep.races, rep.blocks, rep.expenses), (3, 1, 1, 1, 1));
        assert_eq!(rep.ignored_sheets, vec!["Info"]);
        let plan = rt.store.read(&PLAN_ENTRIES).unwrap().unwrap();
        let plan = plan.lazy().sort(["date"], Default::default()).collect().unwrap();
        assert_eq!(col_str(&plan, "id")[0], "sheet:2026-12-28");
        assert_eq!(col_str(&plan, "status"), vec!["planned", "planned", "done"]);
        assert_eq!(col_str(&plan, "feeling")[2], "lehké\nSkutečnost: 8 km za 45 min");

        // úprava v runlabu (vazba na aktivitu, stav) přežije další import
        let mut edited = plan.clone().lazy().filter(col("id").eq(lit("sheet:2026-12-29"))).collect().unwrap();
        edited.with_column(Series::new("activity_id".into(), ["garmin-bridge:1"])).unwrap();
        edited.with_column(Series::new("status".into(), ["skipped"])).unwrap();
        rt.store.upsert(&PLAN_ENTRIES, edited).unwrap();
        let rep = import(&rt, body(v.clone()), today).unwrap();
        assert_eq!(rep.profile_changed, 0, "beze změny se profil nepřepisuje");
        let plan = rt.store.read(&PLAN_ENTRIES).unwrap().unwrap();
        let p = plan.lazy().filter(col("id").eq(lit("sheet:2026-12-29"))).collect().unwrap();
        assert_eq!(col_str(&p, "activity_id"), vec!["garmin-bridge:1"]);
        assert_eq!(col_str(&p, "status"), vec!["skipped"]);

        // co z tabulky zmizí, zmizí i z runlabu; ruční záznamy zůstanou
        let manual = df!("id" => ["manual:x"], "athlete_id" => [1i64], "source" => ["manual"], "external_id" => ["x"],
                         "date" => ["2027-01-02"], "text" => ["ručně"]).unwrap();
        rt.store.upsert(&PLAN_ENTRIES, manual).unwrap();
        let v2 = json!({"sheets": [
            {"name": "Tréninkový plán 2027", "values": [["28/12 - 3/1", "1", "Pondělí", "Volný běh 10km"]]},
            {"name": "Poznámky", "values": []}
        ]});
        let rep = import(&rt, body(v2), today).unwrap();
        assert_eq!(rep.plan_removed, 2);
        assert_eq!(rep.removed, 2, "závod i blokace zmizely");
        let plan = rt.store.read(&PLAN_ENTRIES).unwrap().unwrap();
        let mut ids = col_str(&plan, "id");
        ids.sort();
        assert_eq!(ids, vec!["manual:x", "sheet:2026-12-28"]);
        assert_eq!(rt.store.read(&EXPENSES).unwrap().unwrap().height(), 1, "platby nepřišly = beze změny");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zavody_jen_na_prani() {
        let (rt, dir) = rt("zavody");
        let v = json!({"sheets": [{"name": "Poznámky", "values": [["Půlmaraton Test", "18.4.2027", "čas: 1:52:00"], ["Dovolená", "1.-7.8.2027", ""]]}]});
        rt.set_config(ID, &[("races".to_string(), "ano".to_string())].into()).unwrap();
        assert_eq!(import(&rt, body(v.clone()), d(2026, 12, 22)).unwrap().races, 1);
        // výchozí stav: závody se berou z Garminu, dřív importované z tabulky zmizí, blokace zůstávají
        rt.set_config(ID, &[("races".to_string(), "ne".to_string())].into()).unwrap();
        let rep = import(&rt, body(v), d(2026, 12, 22)).unwrap();
        assert_eq!((rep.races, rep.blocks, rep.removed), (0, 1, 1));
        assert_eq!(rt.store.read(&RACES).unwrap().unwrap().height(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn starsi_roky_se_nemazou() {
        let (rt, dir) = rt("roky");
        let today = d(2026, 12, 22);
        let old = json!({"sheets": [{"name": "Tréninkový plán 2025", "values": [["6/1 - 12/1", "1", "Pondělí", "Běh"]]}]});
        import(&rt, body(old), today).unwrap();
        let new = json!({"sheets": [{"name": "Tréninkový plán 2027", "values": [["4/1 - 10/1", "1", "Pondělí", "Běh"]]}]});
        let rep = import(&rt, body(new), today).unwrap();
        assert_eq!(rep.plan_removed, 0, "list 2025 nepřišel, jeho dny zůstávají");
        assert_eq!(rt.store.read(&PLAN_ENTRIES).unwrap().unwrap().height(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
