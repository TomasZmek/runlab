//! Ruční zápis (#15): aktivita, položka plánu a závod se zdrojem `manual`.
//!
//! Patří do jádra, aby runlab dával smysl i bez modulů (BLUEPRINT kap. 9, krok 3). Zapisuje do
//! kanonických tabulek přes `store::upsert`; smazat jde jen ručně zapsané záznamy. Stav, RPE a pocity
//! položky plánu jdou upravit u každého zdroje (plán od trenérky vyplňuje sportovec).
use crate::{
    audit::audit,
    auth::may,
    runtime::Runtime,
    schema::{record_id, Table, ACTIVITIES, DEFAULT_ATHLETE, PLAN_ENTRIES, RACES, SOURCE_MANUAL},
    web::{col_f64, col_str, esc, hms, num},
};
use anyhow::{anyhow, bail, Result};
use axum::{
    extract::{Path as UrlPath, State},
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Form, Router,
};
use chrono::{Datelike, Local, NaiveDate, NaiveTime};
use polars::prelude::*;
use rand::{rngs::OsRng, RngCore};
use std::{collections::BTreeMap, sync::Arc};

pub(crate) type F = BTreeMap<String, String>;

/// Typy aktivit pro ruční zápis (klíče jako u Garminu, ať se počítají do objemu stejně).
pub const ACTIVITY_TYPES: &[(&str, &str)] = &[
    ("running", "běh"),
    ("trail_running", "trailový běh"),
    ("treadmill_running", "běh na pásu"),
    ("cycling", "kolo"),
    ("walking", "chůze"),
    ("hiking", "turistika"),
    ("swimming", "plavání"),
    ("strength_training", "posilování"),
    ("other", "jiné"),
];

/// Stavy položky plánu.
pub const PLAN_STATUS: &[(&str, &str)] =
    &[("planned", "naplánováno"), ("modified", "upraveno"), ("done", "hotovo"), ("skipped", "vynecháno")];

fn label<'a>(list: &'a [(&str, &'a str)], key: &str) -> &'a str {
    list.iter().find(|(k, _)| *k == key).map(|(_, l)| *l).unwrap_or("")
}

pub fn router(rt: Arc<Runtime>) -> Router {
    Router::new()
        .route("/aktivity/nova", get(activity_page).post(activity_create))
        .route("/aktivity/{id}/smazat", post(activity_delete))
        .route("/plan", get(plan_page).post(plan_create))
        .route("/plan/{id}", get(plan_edit_page).post(plan_update))
        .route("/plan/{id}/smazat", post(plan_delete))
        .route("/zavody", get(races_page).post(race_create))
        .route("/zavody/{id}/smazat", post(race_delete))
        .with_state(rt)
}

// ---------- převody hodnot z formuláře ----------

fn new_id() -> (String, String) {
    let mut b = [0u8; 6];
    OsRng.fill_bytes(&mut b);
    let ext: String = b.iter().map(|x| format!("{x:02x}")).collect();
    (record_id(SOURCE_MANUAL, &ext), ext)
}

pub fn parse_date(s: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").map_err(|_| anyhow!("datum ve tvaru RRRR-MM-DD"))
}

/// Číslo s desetinnou čárkou i tečkou; prázdné = None.
pub fn parse_num(s: &str, what: &str, min: f64, max: f64) -> Result<Option<f64>> {
    let s = s.trim().replace(',', ".");
    if s.is_empty() {
        return Ok(None);
    }
    let v: f64 = s.parse().map_err(|_| anyhow!("{what}: neplatné číslo"))?;
    if !(min..=max).contains(&v) {
        bail!("{what}: mimo rozsah {min}–{max}");
    }
    Ok(Some(v))
}

/// Doba `h:mm:ss`, `mm:ss` nebo jen minuty; prázdné = None.
pub fn parse_duration(s: &str) -> Result<Option<f64>> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let parts: Vec<&str> = s.split(':').collect();
    let n = |x: &str| x.trim().parse::<u32>().map_err(|_| anyhow!("doba ve tvaru h:mm:ss, mm:ss nebo minuty"));
    let secs = match parts.as_slice() {
        [m] => n(m)? * 60,
        [m, sec] => n(m)? * 60 + n(sec)?,
        [h, m, sec] => n(h)? * 3600 + n(m)? * 60 + n(sec)?,
        _ => bail!("doba ve tvaru h:mm:ss, mm:ss nebo minuty"),
    };
    if secs == 0 || secs > 7 * 24 * 3600 {
        bail!("doba mimo rozsah");
    }
    Ok(Some(secs as f64))
}

fn text(f: &F, k: &str, max: usize) -> Result<String> {
    let v = f.get(k).map(|s| s.trim()).unwrap_or("").to_string();
    if v.chars().count() > max {
        bail!("text je delší než {max} znaků");
    }
    Ok(v)
}

fn fv<'a>(f: &'a F, k: &str) -> &'a str {
    f.get(k).map(String::as_str).unwrap_or("")
}

fn opt(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

// ---------- práce s tabulkami ----------

/// Jeden řádek tabulky podle `id`.
pub(crate) fn find(rt: &Runtime, table: &Table, id: &str) -> Result<Option<DataFrame>> {
    let Some(df) = rt.store.read(table)? else { return Ok(None) };
    let row = df.lazy().filter(col("id").eq(lit(id))).collect()?;
    Ok((row.height() > 0).then_some(row))
}

/// Smaže ručně zapsaný záznam; záznam z jiného zdroje smazat nejde (přepsal by ho další import).
pub(crate) fn delete_manual(rt: &Runtime, table: &Table, id: &str) -> Result<()> {
    let row = find(rt, table, id)?.ok_or_else(|| anyhow!("záznam neexistuje"))?;
    if col_str(&row, "source").first().map(String::as_str) != Some(SOURCE_MANUAL) {
        bail!("smazat jde jen ručně zapsaný záznam");
    }
    rt.store.delete_ids(table, &[id.to_string()])?;
    Ok(())
}

pub fn activity_row(f: &F) -> Result<DataFrame> {
    let d = parse_date(fv(f, "date"))?;
    let time = match fv(f, "time").trim() {
        "" => NaiveTime::from_hms_opt(12, 0, 0).unwrap(),
        t => NaiveTime::parse_from_str(t, "%H:%M").map_err(|_| anyhow!("čas ve tvaru HH:MM"))?,
    };
    let typ = fv(f, "type");
    if !ACTIVITY_TYPES.iter().any(|(k, _)| *k == typ) {
        bail!("neznámý typ aktivity");
    }
    let dist = parse_num(fv(f, "distance_km"), "vzdálenost", 0.0, 1000.0)?.map(|km| km * 1000.0);
    let dur = parse_duration(fv(f, "duration"))?;
    if dist.is_none() && dur.is_none() {
        bail!("vyplň aspoň vzdálenost nebo dobu");
    }
    let speed = match (dist, dur) {
        (Some(m), Some(s)) if m > 0.0 => Some(m / s),
        _ => None,
    };
    let mut name = text(f, "name", 120)?;
    if name.is_empty() {
        name = label(ACTIVITY_TYPES, typ).to_string();
    }
    let (id, ext) = new_id();
    let w = d.iso_week();
    Ok(df!(
        "id" => [id], "athlete_id" => [DEFAULT_ATHLETE], "source" => [SOURCE_MANUAL], "external_id" => [ext],
        "start" => [format!("{d} {}", time.format("%H:%M:%S"))], "date" => [d.to_string()],
        "week" => [format!("{}-W{:02}", w.year(), w.week())], "month" => [format!("{}-{:02}", d.year(), d.month())],
        "name" => [name], "type" => [typ.to_string()], "distance_m" => [dist], "duration_s" => [dur],
        "avg_hr" => [parse_num(fv(f, "avg_hr"), "průměrný tep", 30.0, 250.0)?],
        "max_hr" => [parse_num(fv(f, "max_hr"), "maximální tep", 30.0, 250.0)?],
        "elevation_m" => [parse_num(fv(f, "elevation_m"), "převýšení", 0.0, 20000.0)?],
        "kcal" => [parse_num(fv(f, "kcal"), "kcal", 0.0, 20000.0)?],
        "avg_speed" => [speed]
    )?)
}

fn plan_status(f: &F) -> Result<String> {
    let s = fv(f, "status");
    if s.is_empty() {
        return Ok("planned".into());
    }
    if !PLAN_STATUS.iter().any(|(k, _)| *k == s) {
        bail!("neznámý stav");
    }
    Ok(s.into())
}

pub fn plan_row(f: &F) -> Result<DataFrame> {
    let d = parse_date(fv(f, "date"))?;
    let txt = text(f, "text", 2000)?;
    if txt.is_empty() {
        bail!("vyplň text tréninku");
    }
    let (id, ext) = new_id();
    Ok(df!(
        "id" => [id], "athlete_id" => [DEFAULT_ATHLETE], "source" => [SOURCE_MANUAL], "external_id" => [ext],
        "date" => [d.to_string()], "text" => [txt], "status" => [plan_status(f)?],
        "rpe" => [parse_num(fv(f, "rpe"), "RPE", 1.0, 10.0)?], "feeling" => [opt(text(f, "feeling", 2000)?)],
        "activity_id" => [None::<String>]
    )?)
}

pub fn race_row(f: &F) -> Result<DataFrame> {
    let d = parse_date(fv(f, "date"))?;
    let name = text(f, "name", 120)?;
    if name.is_empty() {
        bail!("vyplň název závodu");
    }
    let (id, ext) = new_id();
    Ok(df!(
        "id" => [id], "athlete_id" => [DEFAULT_ATHLETE], "source" => [SOURCE_MANUAL], "external_id" => [ext],
        "date" => [d.to_string()], "name" => [name],
        "distance_m" => [parse_num(fv(f, "distance_km"), "vzdálenost", 0.0, 1000.0)?.map(|km| km * 1000.0)],
        "goal_time_s" => [parse_duration(fv(f, "goal_time"))?], "note" => [opt(text(f, "note", 2000)?)]
    )?)
}

// ---------- stránky ----------

fn msg_html(msg: Option<(&str, bool)>) -> String {
    msg.map(|(m, ok)| format!("<p class=\"{}\">{}</p>", if ok { "ok" } else { "err" }, esc(m))).unwrap_or_default()
}

fn options(list: &[(&str, &str)], selected: &str) -> String {
    list.iter()
        .map(|(k, l)| format!("<option value=\"{k}\"{}>{l}</option>", if *k == selected { " selected" } else { "" }))
        .collect()
}

fn today() -> String {
    Local::now().date_naive().to_string()
}

fn bad(body: Html<String>) -> Response {
    (StatusCode::BAD_REQUEST, body).into_response()
}

fn delete_button(path: &str) -> String {
    format!(
        "<form method=\"post\" action=\"{path}\" style=\"display:inline\" onsubmit=\"return confirm('Opravdu smazat?')\"><button>Smazat</button></form>"
    )
}

fn activity_view(rt: &Runtime, msg: Option<(&str, bool)>) -> Html<String> {
    let mut b = format!(
        "<h2>Nová aktivita</h2>{}<form method=\"post\" action=\"/aktivity/nova\">\
         <p><label>Datum<br><input name=\"date\" type=\"date\" value=\"{}\" required></label> \
         <label>Čas začátku<br><input name=\"time\" type=\"time\"></label> \
         <label>Typ<br><select name=\"type\">{}</select></label></p>\
         <p><label>Název<br><input name=\"name\" size=\"40\" placeholder=\"např. Lehký běh\"></label></p>\
         <p><label>Vzdálenost (km)<br><input name=\"distance_km\" inputmode=\"decimal\" size=\"8\"></label> \
         <label>Doba (h:mm:ss)<br><input name=\"duration\" size=\"8\" placeholder=\"0:45:00\"></label> \
         <label>Prům. tep<br><input name=\"avg_hr\" inputmode=\"numeric\" size=\"5\"></label> \
         <label>Max. tep<br><input name=\"max_hr\" inputmode=\"numeric\" size=\"5\"></label> \
         <label>Převýšení (m)<br><input name=\"elevation_m\" inputmode=\"numeric\" size=\"6\"></label> \
         <label>kcal<br><input name=\"kcal\" inputmode=\"numeric\" size=\"6\"></label></p>\
         <p><button>Uložit</button></p></form>",
        msg_html(msg),
        today(),
        options(ACTIVITY_TYPES, "running")
    );
    if let Ok(Some(df)) = rt.store.read(&ACTIVITIES) {
        let df = df
            .lazy()
            .filter(col("source").eq(lit(SOURCE_MANUAL)))
            .sort(["start"], SortMultipleOptions::default().with_order_descending(true))
            .limit(50)
            .collect()
            .unwrap_or_default();
        if df.height() > 0 {
            let (id, start, name, typ) = (col_str(&df, "id"), col_str(&df, "start"), col_str(&df, "name"), col_str(&df, "type"));
            let (dist, dur) = (col_f64(&df, "distance_m"), col_f64(&df, "duration_s"));
            b += "<h3>Ručně zapsané</h3><table><tr><th>Datum</th><th class=\"l\">Název</th><th class=\"l\">Typ</th><th>km</th><th>čas</th><th></th></tr>";
            for i in 0..df.height() {
                b += &format!(
                    "<tr><td>{}</td><td class=\"l\">{}</td><td class=\"l mut\">{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                    esc(start[i].get(..16).unwrap_or(&start[i])),
                    esc(&name[i]),
                    esc(label(ACTIVITY_TYPES, &typ[i])),
                    num(dist[i].map(|d| d / 1000.0), 2),
                    hms(dur[i]),
                    delete_button(&format!("/aktivity/{}/smazat", esc(&id[i])))
                );
            }
            b += "</table>";
        }
    }
    rt.page("Nová aktivita", b)
}

async fn activity_page(State(rt): State<Arc<Runtime>>) -> Html<String> {
    activity_view(&rt, None)
}

async fn activity_create(State(rt): State<Arc<Runtime>>, Form(f): Form<F>) -> Response {
    match activity_row(&f).and_then(|row| rt.store.upsert(&ACTIVITIES, row)) {
        Ok(_) => {
            audit("aktivita-zapsana", fv(&f, "date"));
            activity_view(&rt, Some(("Aktivita uložena.", true))).into_response()
        }
        Err(e) => bad(activity_view(&rt, Some((&format!("{e:#}"), false)))),
    }
}

async fn activity_delete(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    match delete_manual(&rt, &ACTIVITIES, &id) {
        Ok(()) => {
            audit("data-smazano", &format!("activities {id}"));
            activity_view(&rt, Some(("Aktivita smazána.", true))).into_response()
        }
        Err(e) => bad(activity_view(&rt, Some((&format!("{e:#}"), false)))),
    }
}

/// Plán: nadcházející položky a posledních 8 týdnů.
fn plan_view(rt: &Runtime, msg: Option<(&str, bool)>) -> Html<String> {
    let mut b = format!("<h2>Plán</h2>{}", msg_html(msg));
    let from = (Local::now().date_naive() - chrono::Duration::weeks(8)).to_string();
    let rows = rt
        .store
        .read(&PLAN_ENTRIES)
        .ok()
        .flatten()
        .and_then(|df| df.lazy().filter(col("date").gt_eq(lit(from))).sort(["date"], SortMultipleOptions::default()).collect().ok());
    match rows.filter(|df| df.height() > 0) {
        None => b += "<p class=\"mut\">Žádné položky plánu.</p>",
        Some(df) => {
            let (id, date, txt, st, src, feel) = (
                col_str(&df, "id"),
                col_str(&df, "date"),
                col_str(&df, "text"),
                col_str(&df, "status"),
                col_str(&df, "source"),
                col_str(&df, "feeling"),
            );
            let rpe = col_f64(&df, "rpe");
            let edit = may("plan:write");
            b += "<table><tr><th>Datum</th><th class=\"l\">Trénink</th><th class=\"l\">Stav</th><th>RPE</th><th class=\"l\">Pocity</th><th class=\"l\">Zdroj</th><th></th></tr>";
            for i in 0..df.height() {
                let today_cls = if date[i] == today() { " style=\"font-weight:bold\"" } else { "" };
                b += &format!(
                    "<tr{today_cls}><td>{}</td><td class=\"l\">{}</td><td class=\"l\">{}</td><td>{}</td><td class=\"l mut\">{}</td><td class=\"l mut\">{}</td><td>{}</td></tr>",
                    esc(&date[i]),
                    esc(&txt[i]),
                    esc(label(PLAN_STATUS, &st[i])),
                    num(rpe[i], 0),
                    esc(&feel[i]),
                    esc(&src[i]),
                    if edit { format!("<a href=\"/plan/{}\">Upravit</a>", esc(&id[i])) } else { String::new() }
                );
            }
            b += "</table>";
        }
    }
    if may("plan:write") {
        b += &format!(
            "<h3>Nová položka plánu</h3><form method=\"post\" action=\"/plan\">\
             <p><label>Datum<br><input name=\"date\" type=\"date\" value=\"{}\" required></label></p>\
             <p><label>Trénink<br><textarea name=\"text\" rows=\"3\" cols=\"60\" required placeholder=\"např. 10 km volně, 6× rovinka\"></textarea></label></p>\
             <p><button>Přidat</button></p></form>",
            today()
        );
    }
    rt.page("Plán", b)
}

async fn plan_page(State(rt): State<Arc<Runtime>>) -> Html<String> {
    plan_view(&rt, None)
}

async fn plan_create(State(rt): State<Arc<Runtime>>, Form(f): Form<F>) -> Response {
    match plan_row(&f).and_then(|row| rt.store.upsert(&PLAN_ENTRIES, row)) {
        Ok(_) => {
            audit("plan-zapsan", fv(&f, "date"));
            plan_view(&rt, Some(("Položka přidána.", true))).into_response()
        }
        Err(e) => bad(plan_view(&rt, Some((&format!("{e:#}"), false)))),
    }
}

fn plan_edit_view(rt: &Runtime, id: &str, msg: Option<(&str, bool)>) -> Result<Html<String>> {
    let row = find(rt, &PLAN_ENTRIES, id)?.ok_or_else(|| anyhow!("položka plánu neexistuje"))?;
    let s = |k: &str| col_str(&row, k).into_iter().next().unwrap_or_default();
    let manual = s("source") == SOURCE_MANUAL;
    let rpe = num(col_f64(&row, "rpe").first().copied().flatten(), 0).replace('–', "");
    // aktivity téhož dne k propojení
    let acts = rt
        .store
        .read(&ACTIVITIES)?
        .and_then(|df| df.lazy().filter(col("date").eq(lit(s("date")))).collect().ok())
        .unwrap_or_default();
    let linked = s("activity_id");
    let mut act_opts = String::from("<option value=\"\">–</option>");
    let (aid, aname, adist) = (col_str(&acts, "id"), col_str(&acts, "name"), col_f64(&acts, "distance_m"));
    for i in 0..acts.height() {
        act_opts += &format!(
            "<option value=\"{}\"{}>{} ({} km)</option>",
            esc(&aid[i]),
            if aid[i] == linked { " selected" } else { "" },
            esc(&aname[i]),
            num(adist[i].map(|d| d / 1000.0), 1)
        );
    }
    let head = if manual {
        format!(
            "<p><label>Datum<br><input name=\"date\" type=\"date\" value=\"{}\" required></label></p>\
             <p><label>Trénink<br><textarea name=\"text\" rows=\"3\" cols=\"60\" required>{}</textarea></label></p>",
            esc(&s("date")),
            esc(&s("text"))
        )
    } else {
        format!(
            "<p><b>{}</b>: {}</p><p class=\"mut\">Zdroj {}: datum a text se mění ve zdroji.</p>",
            esc(&s("date")),
            esc(&s("text")),
            esc(&s("source"))
        )
    };
    let mut b = format!(
        "<h2>Položka plánu</h2>{}<form method=\"post\" action=\"/plan/{}\">{head}\
         <p><label>Stav<br><select name=\"status\">{}</select></label> \
         <label>RPE (1–10)<br><input name=\"rpe\" inputmode=\"numeric\" size=\"4\" value=\"{rpe}\"></label> \
         <label>Aktivita<br><select name=\"activity_id\">{act_opts}</select></label></p>\
         <p><label>Pocity<br><textarea name=\"feeling\" rows=\"3\" cols=\"60\">{}</textarea></label></p>\
         <p><button>Uložit</button> <a href=\"/plan\">Zpět</a></p></form>",
        msg_html(msg),
        esc(id),
        options(PLAN_STATUS, &s("status")),
        esc(&s("feeling"))
    );
    if manual {
        b += &delete_button(&format!("/plan/{}/smazat", esc(id)));
    }
    Ok(rt.page("Položka plánu", b))
}

async fn plan_edit_page(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    match plan_edit_view(&rt, &id, None) {
        Ok(h) => h.into_response(),
        Err(e) => (StatusCode::NOT_FOUND, format!("{e:#}")).into_response(),
    }
}

/// Úprava položky: stav, RPE, pocity a vazba na aktivitu vždy, datum a text jen u ručních.
pub fn plan_update_row(old: &DataFrame, f: &F) -> Result<DataFrame> {
    let manual = col_str(old, "source").first().map(String::as_str) == Some(SOURCE_MANUAL);
    let mut row = old.clone();
    let mut set_str = |name: &str, v: Option<String>| -> Result<()> {
        row.with_column(Series::new(name.into(), [v]))?;
        Ok(())
    };
    if manual {
        set_str("date", Some(parse_date(fv(f, "date"))?.to_string()))?;
        let txt = text(f, "text", 2000)?;
        if txt.is_empty() {
            bail!("vyplň text tréninku");
        }
        set_str("text", Some(txt))?;
    }
    set_str("status", Some(plan_status(f)?))?;
    set_str("feeling", opt(text(f, "feeling", 2000)?))?;
    set_str("activity_id", opt(text(f, "activity_id", 200)?))?;
    row.with_column(Series::new("rpe".into(), [parse_num(fv(f, "rpe"), "RPE", 1.0, 10.0)?]))?;
    Ok(row)
}

async fn plan_update(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>, Form(f): Form<F>) -> Response {
    let res = find(&rt, &PLAN_ENTRIES, &id)
        .and_then(|r| r.ok_or_else(|| anyhow!("položka plánu neexistuje")))
        .and_then(|old| plan_update_row(&old, &f))
        .and_then(|row| rt.store.upsert(&PLAN_ENTRIES, row));
    match res {
        Ok(_) => {
            audit("plan-upraven", &id);
            Redirect::to("/plan").into_response()
        }
        Err(e) => match plan_edit_view(&rt, &id, Some((&format!("{e:#}"), false))) {
            Ok(h) => (StatusCode::BAD_REQUEST, h).into_response(),
            Err(e) => (StatusCode::NOT_FOUND, format!("{e:#}")).into_response(),
        },
    }
}

async fn plan_delete(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    match delete_manual(&rt, &PLAN_ENTRIES, &id) {
        Ok(()) => {
            audit("data-smazano", &format!("plan_entries {id}"));
            plan_view(&rt, Some(("Položka smazána.", true))).into_response()
        }
        Err(e) => bad(plan_view(&rt, Some((&format!("{e:#}"), false)))),
    }
}

fn races_view(rt: &Runtime, msg: Option<(&str, bool)>) -> Html<String> {
    let mut b = format!("<h2>Závody</h2>{}", msg_html(msg));
    let df = rt
        .store
        .read(&RACES)
        .ok()
        .flatten()
        .and_then(|df| df.lazy().sort(["date"], SortMultipleOptions::default()).collect().ok())
        .unwrap_or_default();
    if df.height() == 0 {
        b += "<p class=\"mut\">Žádné závody.</p>";
    } else {
        let (id, date, name, note, src) =
            (col_str(&df, "id"), col_str(&df, "date"), col_str(&df, "name"), col_str(&df, "note"), col_str(&df, "source"));
        let (dist, goal) = (col_f64(&df, "distance_m"), col_f64(&df, "goal_time_s"));
        let now = today();
        let edit = may("plan:write");
        b += "<table><tr><th>Datum</th><th class=\"l\">Závod</th><th>km</th><th>cíl</th><th>za</th><th class=\"l\">Poznámka</th><th></th></tr>";
        for i in 0..df.height() {
            let days = match (parse_date(&date[i]), parse_date(&now)) {
                (Ok(d), Ok(n)) if d >= n => format!("{} dní", (d - n).num_days()),
                _ => "–".into(),
            };
            b += &format!(
                "<tr><td>{}</td><td class=\"l\">{}</td><td>{}</td><td>{}</td><td>{days}</td><td class=\"l mut\">{}</td><td>{}</td></tr>",
                esc(&date[i]),
                esc(&name[i]),
                num(dist[i].map(|d| d / 1000.0), 2),
                hms(goal[i]),
                esc(&note[i]),
                if edit && src[i] == SOURCE_MANUAL { delete_button(&format!("/zavody/{}/smazat", esc(&id[i]))) } else { String::new() }
            );
        }
        b += "</table>";
    }
    if may("plan:write") {
        b += "<h3>Nový závod</h3><form method=\"post\" action=\"/zavody\">\
              <p><label>Datum<br><input name=\"date\" type=\"date\" required></label> \
              <label>Název<br><input name=\"name\" size=\"40\" required></label></p>\
              <p><label>Vzdálenost (km)<br><input name=\"distance_km\" inputmode=\"decimal\" size=\"8\"></label> \
              <label>Cílový čas (h:mm:ss)<br><input name=\"goal_time\" size=\"8\"></label></p>\
              <p><label>Poznámka<br><textarea name=\"note\" rows=\"2\" cols=\"60\"></textarea></label></p>\
              <p><button>Přidat</button></p></form>";
    }
    rt.page("Závody", b)
}

async fn races_page(State(rt): State<Arc<Runtime>>) -> Html<String> {
    races_view(&rt, None)
}

async fn race_create(State(rt): State<Arc<Runtime>>, Form(f): Form<F>) -> Response {
    match race_row(&f).and_then(|row| rt.store.upsert(&RACES, row)) {
        Ok(_) => {
            audit("zavod-zapsan", fv(&f, "name").trim());
            races_view(&rt, Some(("Závod přidán.", true))).into_response()
        }
        Err(e) => bad(races_view(&rt, Some((&format!("{e:#}"), false)))),
    }
}

async fn race_delete(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    match delete_manual(&rt, &RACES, &id) {
        Ok(()) => {
            audit("data-smazano", &format!("races {id}"));
            races_view(&rt, Some(("Závod smazán.", true))).into_response()
        }
        Err(e) => bad(races_view(&rt, Some((&format!("{e:#}"), false)))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{tests::TempDir, Store};

    fn form(pairs: &[(&str, &str)]) -> F {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn prevody() {
        assert_eq!(parse_duration("45").unwrap(), Some(2700.0));
        assert_eq!(parse_duration("45:30").unwrap(), Some(2730.0));
        assert_eq!(parse_duration("1:02:03").unwrap(), Some(3723.0));
        assert_eq!(parse_duration("").unwrap(), None);
        assert!(parse_duration("1:xx").is_err());
        assert!(parse_duration("0").is_err());
        assert_eq!(parse_num("10,5", "x", 0.0, 100.0).unwrap(), Some(10.5));
        assert!(parse_num("500", "x", 0.0, 100.0).is_err());
        assert!(parse_date("2026-13-01").is_err());
    }

    #[test]
    fn aktivita_jde_do_objemu() {
        let row = activity_row(&form(&[
            ("date", "2026-01-07"),
            ("time", "07:15"),
            ("type", "running"),
            ("distance_km", "10"),
            ("duration", "50:00"),
            ("avg_hr", "145"),
        ]))
        .unwrap();
        assert_eq!(col_str(&row, "source"), vec!["manual"]);
        assert_eq!(col_str(&row, "week"), vec!["2026-W02"]);
        assert_eq!(col_str(&row, "start"), vec!["2026-01-07 07:15:00"]);
        assert!((col_f64(&row, "avg_speed")[0].unwrap() - 10000.0 / 3000.0).abs() < 1e-9);
        assert_eq!(col_str(&row, "name"), vec!["běh"]);

        let dir = TempDir::new("manual");
        let store = Store::open(&dir.0).unwrap();
        store.upsert(&ACTIVITIES, row).unwrap();
        let v = crate::activities::volume(&store.read(&ACTIVITIES).unwrap().unwrap(), "week").unwrap();
        assert_eq!(col_f64(&v, "km"), vec![Some(10.0)]);

        assert!(activity_row(&form(&[("date", "2026-01-07"), ("type", "running")])).is_err(), "bez vzdálenosti i doby");
        assert!(activity_row(&form(&[("date", "2026-01-07"), ("type", "lezení"), ("duration", "30")])).is_err());
    }

    #[test]
    fn plan_uprava_a_mazani() {
        let dir = TempDir::new("manual-plan");
        let store = Store::open(&dir.0).unwrap();
        let row = plan_row(&form(&[("date", "2026-01-07"), ("text", "10 km volně")])).unwrap();
        let id = col_str(&row, "id")[0].clone();
        assert_eq!(col_str(&row, "status"), vec!["planned"]);
        store.upsert(&PLAN_ENTRIES, row.clone()).unwrap();

        let upd = plan_update_row(&row, &form(&[("date", "2026-01-08"), ("text", "12 km"), ("status", "done"), ("rpe", "6"), ("feeling", "dobře")])).unwrap();
        store.upsert(&PLAN_ENTRIES, upd).unwrap();
        let all = store.read(&PLAN_ENTRIES).unwrap().unwrap();
        assert_eq!(all.height(), 1);
        assert_eq!(col_str(&all, "date"), vec!["2026-01-08"]);
        assert_eq!(col_str(&all, "status"), vec!["done"]);
        assert_eq!(col_f64(&all, "rpe"), vec![Some(6.0)]);
        assert!(plan_update_row(&row, &form(&[("date", "2026-01-08"), ("text", "x"), ("rpe", "11")])).is_err());

        // položka z jiného zdroje: datum a text zůstanou, stav jde změnit
        let foreign = df!("id" => ["sheet:1"], "athlete_id" => [1i64], "source" => ["sheet"], "date" => ["2026-01-09"], "text" => ["intervaly"], "status" => ["planned"]).unwrap();
        let upd = plan_update_row(&foreign, &form(&[("date", "2030-01-01"), ("text", "jiné"), ("status", "skipped")])).unwrap();
        assert_eq!(col_str(&upd, "date"), vec!["2026-01-09"]);
        assert_eq!(col_str(&upd, "text"), vec!["intervaly"]);
        assert_eq!(col_str(&upd, "status"), vec!["skipped"]);
        store.upsert(&PLAN_ENTRIES, upd).unwrap();

        store.delete_ids(&PLAN_ENTRIES, &[id]).unwrap();
        assert_eq!(col_str(&store.read(&PLAN_ENTRIES).unwrap().unwrap(), "id"), vec!["sheet:1"]);
    }

    #[test]
    fn zavod() {
        let row = race_row(&form(&[("date", "2026-04-12"), ("name", "Půlmaraton"), ("distance_km", "21,0975"), ("goal_time", "1:45:00")])).unwrap();
        assert_eq!(col_f64(&row, "goal_time_s"), vec![Some(6300.0)]);
        assert!((col_f64(&row, "distance_m")[0].unwrap() - 21097.5).abs() < 1e-6);
        assert!(race_row(&form(&[("date", "2026-04-12")])).is_err());
    }
}
