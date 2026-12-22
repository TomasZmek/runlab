//! Kalendář plán vs. skutečnost (#16): měsíc po týdnech, v každém dni položky plánu, aktivity,
//! závody a blokace (dovolená, služebka, nemoc). Aktivita se k položce plánu spáruje ručně
//! (`plan_entries.activity_id`) nebo automaticky podle data a typu.
use crate::{
    activities,
    audit::audit,
    auth::may,
    manual::{parse_date, ACTIVITY_TYPES, PLAN_STATUS},
    runtime::Runtime,
    schema::{record_id, ACTIVITIES, CALENDAR_BLOCKS, DEFAULT_ATHLETE, PLAN_ENTRIES, RACES, SOURCE_MANUAL},
    web::{col_f64, col_str, esc, num},
};
use anyhow::{anyhow, bail, Result};
use axum::{
    extract::{Path as UrlPath, Query, State},
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Form, Router,
};
use chrono::{Datelike, Duration, Local, NaiveDate};
use polars::prelude::*;
use rand::{rngs::OsRng, RngCore};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

/// Druhy blokací v kalendáři.
pub const BLOCK_KINDS: &[(&str, &str)] =
    &[("vacation", "dovolená"), ("travel", "služebka"), ("illness", "nemoc"), ("other", "jiné")];

pub fn router(rt: Arc<Runtime>) -> Router {
    Router::new()
        .route("/kalendar", get(calendar_page))
        .route("/kalendar/blokace", post(block_create))
        .route("/kalendar/blokace/{id}/smazat", post(block_delete))
        .with_state(rt)
}

// ---------- data ----------

#[derive(Clone, Debug, Default)]
pub struct Act {
    pub id: String,
    pub date: String,
    pub name: String,
    pub typ: String,
    pub km: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub id: String,
    pub date: String,
    pub text: String,
    pub status: String,
    pub activity_id: String,
}

/// Skupina typů aktivity, kterou položka plánu podle textu nejspíš myslí (výchozí je běh).
pub fn plan_kind(text: &str) -> &'static str {
    let t = text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if has(&["kolo", "cykl", "bike", "spinning"]) {
        "cycling"
    } else if has(&["plav", "bazén", "swim"]) {
        "swimming"
    } else if has(&["posil", "síla", "silov", "gym", "core"]) {
        "strength"
    } else if has(&["chůze", "procház", "turist", "hike"]) {
        "walking"
    } else if has(&["volno", "odpočin", "rest"]) {
        "rest"
    } else {
        "running"
    }
}

pub(crate) fn act_kind(typ: &str) -> &'static str {
    match typ {
        t if t.contains("running") => "running",
        t if t.contains("cycling") || t.contains("biking") => "cycling",
        t if t.contains("swim") => "swimming",
        t if t.contains("strength") => "strength",
        "walking" | "hiking" => "walking",
        _ => "other",
    }
}

/// Spárování plánu s aktivitami: ruční vazba má přednost, pak automaticky stejný den a stejná
/// skupina typu, každá aktivita nejvýš jednou. Vrací mapu id položky → (id aktivity, automaticky?).
pub fn pair(plans: &[Plan], acts: &[Act]) -> HashMap<String, (String, bool)> {
    let mut out = HashMap::new();
    let mut used: HashSet<String> = HashSet::new();
    for p in plans.iter().filter(|p| !p.activity_id.is_empty()) {
        used.insert(p.activity_id.clone());
        out.insert(p.id.clone(), (p.activity_id.clone(), false));
    }
    for p in plans.iter().filter(|p| p.activity_id.is_empty() && p.status != "skipped") {
        let kind = plan_kind(&p.text);
        if kind == "rest" {
            continue;
        }
        if let Some(a) = acts.iter().find(|a| a.date == p.date && !used.contains(&a.id) && act_kind(&a.typ) == kind) {
            used.insert(a.id.clone());
            out.insert(p.id.clone(), (a.id.clone(), true));
        }
    }
    out
}

pub(crate) fn load_acts(rt: &Runtime, from: &str, to: &str) -> Result<Vec<Act>> {
    let Some(df) = rt.store.read(&ACTIVITIES)? else { return Ok(vec![]) };
    let df = df.lazy().filter(col("date").gt_eq(lit(from)).and(col("date").lt_eq(lit(to)))).collect()?;
    let trust = rt.trust();
    let df = activities::dedupe(&df, &trust.iter().map(String::as_str).collect::<Vec<_>>())?;
    let df = df.lazy().sort(["start"], SortMultipleOptions::default()).collect()?;
    let (id, date, name, typ) = (col_str(&df, "id"), col_str(&df, "date"), col_str(&df, "name"), col_str(&df, "type"));
    let dist = col_f64(&df, "distance_m");
    Ok((0..df.height())
        .map(|i| Act { id: id[i].clone(), date: date[i].clone(), name: name[i].clone(), typ: typ[i].clone(), km: dist[i].map(|d| d / 1000.0) })
        .collect())
}

pub(crate) fn load_plans(rt: &Runtime, from: &str, to: &str) -> Result<Vec<Plan>> {
    let Some(df) = rt.store.read(&PLAN_ENTRIES)? else { return Ok(vec![]) };
    let df = df
        .lazy()
        .filter(col("date").gt_eq(lit(from)).and(col("date").lt_eq(lit(to))))
        .sort(["date"], SortMultipleOptions::default())
        .collect()?;
    let (id, date, text, st, aid) =
        (col_str(&df, "id"), col_str(&df, "date"), col_str(&df, "text"), col_str(&df, "status"), col_str(&df, "activity_id"));
    Ok((0..df.height())
        .map(|i| Plan { id: id[i].clone(), date: date[i].clone(), text: text[i].clone(), status: st[i].clone(), activity_id: aid[i].clone() })
        .collect())
}

/// (id, od, do, druh, poznámka, zdroj) blokací, které zasahují do rozsahu.
pub(crate) type Block = (String, String, String, String, String, String);

pub(crate) fn load_blocks(rt: &Runtime, from: &str, to: &str) -> Result<Vec<Block>> {
    let Some(df) = rt.store.read(&CALENDAR_BLOCKS)? else { return Ok(vec![]) };
    let df = df.lazy().filter(col("start_date").lt_eq(lit(to)).and(col("end_date").gt_eq(lit(from)))).collect()?;
    let c = |k| col_str(&df, k);
    let (id, s, e, k, n, src) = (c("id"), c("start_date"), c("end_date"), c("kind"), c("note"), c("source"));
    Ok((0..df.height()).map(|i| (id[i].clone(), s[i].clone(), e[i].clone(), k[i].clone(), n[i].clone(), src[i].clone())).collect())
}

pub(crate) fn load_races(rt: &Runtime, from: &str, to: &str) -> Result<Vec<(String, String)>> {
    let Some(df) = rt.store.read(&RACES)? else { return Ok(vec![]) };
    let df = df.lazy().filter(col("date").gt_eq(lit(from)).and(col("date").lt_eq(lit(to)))).collect()?;
    let (d, n) = (col_str(&df, "date"), col_str(&df, "name"));
    Ok((0..df.height()).map(|i| (d[i].clone(), n[i].clone())).collect())
}

pub fn block_row(f: &BTreeMap<String, String>) -> Result<DataFrame> {
    let g = |k: &str| f.get(k).map(|s| s.trim()).unwrap_or("");
    let (s, e) = (parse_date(g("start_date"))?, parse_date(g("end_date"))?);
    if e < s {
        bail!("konec blokace je před začátkem");
    }
    if (e - s).num_days() > 366 {
        bail!("blokace delší než rok");
    }
    let kind = g("kind");
    if !BLOCK_KINDS.iter().any(|(k, _)| *k == kind) {
        bail!("neznámý druh blokace");
    }
    let note = g("note");
    if note.chars().count() > 500 {
        bail!("poznámka je delší než 500 znaků");
    }
    let mut b = [0u8; 6];
    OsRng.fill_bytes(&mut b);
    let ext: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(df!(
        "id" => [record_id(SOURCE_MANUAL, &ext)], "athlete_id" => [DEFAULT_ATHLETE], "source" => [SOURCE_MANUAL],
        "external_id" => [ext], "start_date" => [s.to_string()], "end_date" => [e.to_string()],
        "kind" => [kind.to_string()], "note" => [(!note.is_empty()).then(|| note.to_string())]
    )?)
}

// ---------- stránka ----------

#[derive(Deserialize)]
struct Q {
    mesic: Option<String>,
}

pub(crate) fn month_start(s: Option<&str>) -> NaiveDate {
    s.and_then(|m| NaiveDate::parse_from_str(&format!("{m}-01"), "%Y-%m-%d").ok())
        .unwrap_or_else(|| Local::now().date_naive().with_day(1).unwrap())
}

pub(crate) fn add_months(d: NaiveDate, n: i32) -> NaiveDate {
    let m = d.year() * 12 + d.month0() as i32 + n;
    NaiveDate::from_ymd_opt(m.div_euclid(12), m.rem_euclid(12) as u32 + 1, 1).unwrap()
}

const CSS: &str = "<style>.cal{table-layout:fixed}.cal th{text-align:left}.cal th:last-child{text-align:right;width:9%}\
.cal td{vertical-align:top;text-align:left;height:5.5rem;font-size:.85rem;overflow-wrap:anywhere}\
.cal td.wk{text-align:right}.cal .rest{border-color:#ddd;color:#888}\
.row{display:flex;gap:.75rem;flex-wrap:wrap;align-items:flex-end}.cal .d{color:#888}.cal .out{background:#fafafa;color:#bbb}\
.cal .today{outline:2px solid #2a6;outline-offset:-2px}.cal .blk{background:#fff4e0}\
.cal .p{margin:.15rem 0;padding:.1rem .25rem;border-left:3px solid #999}.cal .done{border-color:#2a6}\
.cal .skipped{border-color:#c33;text-decoration:line-through}.cal .missed{border-color:#e90}\
.cal .a{margin:.15rem 0;color:#246}.cal .r{font-weight:bold;color:#a40}</style>";

fn render(rt: &Runtime, start: NaiveDate, msg: Option<(&str, bool)>) -> Result<Html<String>> {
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
    let paired: HashSet<&String> = pairs.values().map(|(a, _)| a).collect();
    let today = Local::now().date_naive();
    let label = |list: &[(&str, &'static str)], k: &str| list.iter().find(|(x, _)| *x == k).map(|(_, l)| *l).unwrap_or("");

    let mut b = format!(
        "{CSS}<h2>Kalendář {}/{}</h2>{}<p><a href=\"/kalendar?mesic={}\">← předchozí</a> · <a href=\"/kalendar\">dnes</a> · \
         <a href=\"/kalendar?mesic={}\">další →</a></p>\
         <table class=\"cal\"><tr><th>Po</th><th>Út</th><th>St</th><th>Čt</th><th>Pá</th><th>So</th><th>Ne</th><th>týden</th></tr>",
        start.month(),
        start.year(),
        msg.map(|(m, ok)| format!("<p class=\"{}\">{}</p>", if ok { "ok" } else { "err" }, esc(m))).unwrap_or_default(),
        add_months(start, -1).format("%Y-%m"),
        next.format("%Y-%m"),
    );
    let mut d = first;
    while d <= last {
        b += "<tr>";
        let (mut wk_km, mut wk_plan, mut wk_done) = (0.0, 0, 0);
        for _ in 0..7 {
            let ds = d.to_string();
            let block = blocks.iter().find(|x| x.1 <= ds && ds <= x.2);
            let mut cls = vec![];
            if d.month() != start.month() {
                cls.push("out");
            }
            if d == today {
                cls.push("today");
            }
            if block.is_some() {
                cls.push("blk");
            }
            let mut cell = format!("<div class=\"d\">{}.</div>", d.day());
            if let Some(x) = block {
                cell += &format!("<div class=\"mut\">{}</div>", esc(label(BLOCK_KINDS, &x.3)));
            }
            for (_, n) in races.iter().filter(|(rd, _)| *rd == ds) {
                cell += &format!("<div class=\"r\">🏁 {}</div>", esc(n));
            }
            for p in plans.iter().filter(|p| p.date == ds) {
                let rest = plan_kind(&p.text) == "rest";
                if !rest {
                    wk_plan += 1;
                }
                let pa = pairs.get(&p.id);
                let state = match (p.status.as_str(), pa) {
                    _ if rest => "rest",
                    ("skipped", _) => "skipped",
                    ("done", _) | (_, Some(_)) => "done",
                    _ if d < today => "missed",
                    _ => "",
                };
                if state == "done" {
                    wk_done += 1;
                }
                let tip = match pa {
                    Some((_, true)) => " (spárováno automaticky)",
                    Some((_, false)) => " (propojeno)",
                    None if state == "missed" => " (bez aktivity)",
                    None => "",
                };
                let text = esc(&p.text);
                let inner = if may("plan:write") { format!("<a href=\"/plan/{}\">{text}</a>", esc(&p.id)) } else { text };
                cell += &format!(
                    "<div class=\"p {state}\" title=\"{}{tip}\">{inner}</div>",
                    esc(label(PLAN_STATUS, &p.status))
                );
            }
            for a in acts.iter().filter(|a| a.date == ds) {
                if act_kind(&a.typ) == "running" {
                    wk_km += a.km.unwrap_or(0.0);
                }
                let mark = if paired.contains(&a.id) { "✓" } else { "•" };
                let typ = label(ACTIVITY_TYPES, &a.typ);
                cell += &format!(
                    "<div class=\"a\" title=\"{}\">{mark} {} km {}</div>",
                    esc(if typ.is_empty() { &a.typ } else { typ }),
                    num(a.km, 1),
                    esc(&a.name)
                );
            }
            b += &format!("<td class=\"{}\">{cell}</td>", cls.join(" "));
            d += Duration::days(1);
        }
        b += &format!(
            "<td class=\"wk\"><b>{} km</b><br><span class=\"mut\">plán {wk_done}/{wk_plan}</span></td></tr>",
            num(Some(wk_km), 1)
        );
    }
    b += "</table><p class=\"mut\">Zelená = splněno (✓ aktivita spárovaná s plánem), oranžová = minulý trénink bez aktivity, \
          červená = vynecháno. Aktivita se k plánu páruje podle data a typu; ručně jde propojit v detailu položky plánu.</p>";

    if !blocks.is_empty() || may("plan:write") {
        b += "<h3>Blokace</h3>";
    }
    if !blocks.is_empty() {
        b += "<table><tr><th>Od</th><th>Do</th><th class=\"l\">Druh</th><th class=\"l\">Poznámka</th><th></th></tr>";
        for (id, s, e, k, n, src) in &blocks {
            let del = if may("plan:write") && src == SOURCE_MANUAL {
                format!(
                    "<form method=\"post\" action=\"/kalendar/blokace/{}/smazat\" style=\"display:inline\"><button>Smazat</button></form>",
                    esc(id)
                )
            } else {
                String::new()
            };
            b += &format!(
                "<tr><td>{}</td><td>{}</td><td class=\"l\">{}</td><td class=\"l mut\">{}</td><td>{del}</td></tr>",
                esc(s),
                esc(e),
                esc(label(BLOCK_KINDS, k)),
                esc(n)
            );
        }
        b += "</table>";
    }
    if may("plan:write") {
        let kinds: String = BLOCK_KINDS.iter().map(|(k, l)| format!("<option value=\"{k}\">{l}</option>")).collect();
        b += &format!(
            "<form method=\"post\" action=\"/kalendar/blokace\">\
             <p class=\"row\"><label>Od<br><input name=\"start_date\" type=\"date\" required></label> \
             <label>Do<br><input name=\"end_date\" type=\"date\" required></label> \
             <label>Druh<br><select name=\"kind\">{kinds}</select></label> \
             <label>Poznámka<br><input name=\"note\" size=\"30\"></label> \
             <input type=\"hidden\" name=\"mesic\" value=\"{}\"><button>Přidat blokaci</button></p></form>",
            start.format("%Y-%m")
        );
    }
    Ok(rt.page("Kalendář", b))
}

async fn calendar_page(State(rt): State<Arc<Runtime>>, Query(q): Query<Q>) -> Response {
    match render(&rt, month_start(q.mesic.as_deref()), None) {
        Ok(h) => h.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

async fn block_create(State(rt): State<Arc<Runtime>>, Form(f): Form<BTreeMap<String, String>>) -> Response {
    let start = month_start(f.get("mesic").map(String::as_str));
    match block_row(&f).and_then(|row| rt.store.upsert(&CALENDAR_BLOCKS, row)) {
        Ok(_) => {
            audit("blokace-zapsana", f.get("start_date").map(String::as_str).unwrap_or(""));
            Redirect::to(&format!("/kalendar?mesic={}", start.format("%Y-%m"))).into_response()
        }
        Err(e) => match render(&rt, start, Some((&format!("{e:#}"), false))) {
            Ok(h) => (StatusCode::BAD_REQUEST, h).into_response(),
            Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
        },
    }
}

async fn block_delete(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    let res = (|| -> Result<()> {
        let df = rt.store.read(&CALENDAR_BLOCKS)?.ok_or_else(|| anyhow!("blokace neexistuje"))?;
        let row = df.lazy().filter(col("id").eq(lit(id.as_str()))).collect()?;
        match col_str(&row, "source").first().map(String::as_str) {
            Some(SOURCE_MANUAL) => {}
            Some(_) => bail!("smazat jde jen ručně zapsanou blokaci"),
            None => bail!("blokace neexistuje"),
        }
        rt.store.delete_ids(&CALENDAR_BLOCKS, std::slice::from_ref(&id))?;
        Ok(())
    })();
    match res {
        Ok(()) => {
            audit("data-smazano", &format!("calendar_blocks {id}"));
            Redirect::to("/kalendar").into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(id: &str, date: &str, typ: &str) -> Act {
        Act { id: id.into(), date: date.into(), typ: typ.into(), ..Default::default() }
    }

    fn plan(id: &str, date: &str, text: &str) -> Plan {
        Plan { id: id.into(), date: date.into(), text: text.into(), status: "planned".into(), ..Default::default() }
    }

    #[test]
    fn druh_podle_textu() {
        assert_eq!(plan_kind("10 km volně"), "running");
        assert_eq!(plan_kind("Kolo 1:30 Z2"), "cycling");
        assert_eq!(plan_kind("Posilování core"), "strength");
        assert_eq!(plan_kind("Volno"), "rest");
        assert_eq!(plan_kind("Plavání 2 km"), "swimming");
    }

    #[test]
    fn parovani() {
        let acts = vec![
            act("g:1", "2026-01-05", "running"),
            act("g:2", "2026-01-05", "cycling"),
            act("g:3", "2026-01-06", "treadmill_running"),
            act("g:4", "2026-01-07", "running"),
        ];
        let mut manual = plan("p4", "2026-01-07", "kolo");
        manual.activity_id = "g:4".into(); // ruční vazba vyhrává i přes jiný druh
        let mut skipped = plan("p5", "2026-01-06", "běh");
        skipped.status = "skipped".into();
        let plans = vec![
            plan("p1", "2026-01-05", "8 km volně"),
            plan("p2", "2026-01-05", "kolo 1 h"),
            plan("p3", "2026-01-05", "6× rovinka"), // druhý běh téhož dne už nemá aktivitu
            manual,
            skipped,
            plan("p6", "2026-01-08", "volno"),
        ];
        let p = pair(&plans, &acts);
        assert_eq!(p.get("p1"), Some(&("g:1".to_string(), true)));
        assert_eq!(p.get("p2"), Some(&("g:2".to_string(), true)));
        assert_eq!(p.get("p3"), None);
        assert_eq!(p.get("p4"), Some(&("g:4".to_string(), false)));
        assert_eq!(p.get("p5"), None, "vynechané se nepáruje");
        assert_eq!(p.get("p6"), None);
    }

    #[test]
    fn mesice_a_blokace() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        assert_eq!(add_months(d, 1).to_string(), "2027-01-01");
        assert_eq!(add_months(d, -12).to_string(), "2025-12-01");
        assert_eq!(month_start(Some("2026-02")).to_string(), "2026-02-01");
        assert_eq!(month_start(Some("xx")).day(), 1);
        let f = |s: &str, e: &str, k: &str| {
            let m: BTreeMap<String, String> =
                [("start_date", s), ("end_date", e), ("kind", k)].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
            block_row(&m)
        };
        assert!(f("2026-07-01", "2026-07-14", "vacation").is_ok());
        assert!(f("2026-07-14", "2026-07-01", "vacation").is_err());
        assert!(f("2026-07-01", "2026-07-02", "party").is_err());
    }
}
