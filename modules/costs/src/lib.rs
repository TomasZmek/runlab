//! Modul `costs` (#26): náklady na trénink po měsících a za rok.
//!
//! Čte kanonickou tabulku `expenses` (platby z tabulky trenérky přes modul `sheet`) a umí ručně
//! zapsat další výdaje (vybavení, startovné…) se zdrojem `costs`. Mazat jde jen tyto vlastní záznamy;
//! cizí zdroje si spravuje jejich modul.
use anyhow::{bail, Result};
use axum::{
    extract::{Path as UrlPath, Query, State},
    http::StatusCode,
    response::{IntoResponse, Json, Redirect, Response},
    routing::{get, post},
    Form, Router,
};
use chrono::{Datelike, Local, NaiveDate};
use polars::prelude::*;
use runlab_core::{
    audit::audit,
    module::{Capability, Manifest, Module, NavEntry, Widget},
    runtime::Runtime,
    schema::{record_id, DEFAULT_ATHLETE, EXPENSES},
    web::{bars_svg_titled, col_f64, col_str, esc},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub const ID: &str = "costs";

static MANIFEST: Manifest = Manifest {
    id: ID,
    name: "Náklady",
    description: "Náklady na trénink po měsících a za rok (platby z tabulky trenérky a ručně zapsané vybavení, startovné…).",
    version: 1,
    capabilities: &[Capability::View],
    config: &[],
    permissions: &["costs:read", "costs:write"],
    nav: &[NavEntry { label: "Náklady", path: "" }],
    default_enabled: true,
};

/// Kategorie výdajů: první tři plní modul `sheet`, ostatní jdou zapsat ručně.
pub const CATEGORIES: &[(&str, &str)] = &[
    ("plan", "tréninkový plán"),
    ("osobni-trenink", "osobní tréninky"),
    ("vyziva", "výživa"),
    ("vybaveni", "vybavení"),
    ("startovne", "startovné"),
    ("cestovne", "cestovné a ubytování"),
    ("jine", "jiné"),
];
const MANUAL_CATEGORIES: &[&str] = &["vybaveni", "startovne", "cestovne", "vyziva", "jine"];

fn label(cat: &str) -> String {
    CATEGORIES.iter().find(|(k, _)| *k == cat).map(|(_, l)| l.to_string()).unwrap_or_else(|| cat.to_string())
}

/// Jeden výdaj z tabulky `expenses`.
#[derive(Debug, Clone, PartialEq)]
pub struct Expense {
    pub id: String,
    pub source: String,
    pub date: NaiveDate,
    pub category: String,
    pub amount: f64,
    pub currency: String,
    pub note: String,
}

pub fn load(rt: &Runtime) -> Result<Vec<Expense>> {
    let Some(df) = rt.store.read(&EXPENSES)? else {
        return Ok(vec![]);
    };
    let (ids, src, date, cat, cur, note) = (
        col_str(&df, "id"),
        col_str(&df, "source"),
        col_str(&df, "date"),
        col_str(&df, "category"),
        col_str(&df, "currency"),
        col_str(&df, "note"),
    );
    let amount = col_f64(&df, "amount");
    let mut out = vec![];
    for i in 0..df.height() {
        // chybějící datum nebo částka = výdaj nejde zařadit, přeskočí se
        let (Ok(d), Some(a)) = (NaiveDate::parse_from_str(date[i].get(..10).unwrap_or(""), "%Y-%m-%d"), amount[i]) else {
            continue;
        };
        out.push(Expense {
            id: ids[i].clone(),
            source: src[i].clone(),
            date: d,
            category: if cat[i].is_empty() { "jine".into() } else { cat[i].clone() },
            amount: a,
            currency: if cur[i].is_empty() { "CZK".into() } else { cur[i].to_uppercase() },
            note: note[i].clone(),
        });
    }
    out.sort_by(|a, b| a.date.cmp(&b.date).then(a.id.cmp(&b.id)));
    Ok(out)
}

/// Souhrn roku v korunách: kategorie × měsíc. Výdaje v jiné měně se nesčítají, jen spočítají.
#[derive(Debug, Default, PartialEq)]
pub struct Summary {
    pub by_cat: BTreeMap<String, [f64; 12]>,
    pub total: f64,
    pub unpaid: f64,
    pub other_currency: usize,
}

pub fn summary(ex: &[Expense], year: i32) -> Summary {
    let mut s = Summary::default();
    for e in ex.iter().filter(|e| e.date.year() == year) {
        if e.currency != "CZK" {
            s.other_currency += 1;
            continue;
        }
        s.by_cat.entry(e.category.clone()).or_insert([0.0; 12])[e.date.month0() as usize] += e.amount;
        s.total += e.amount;
        // modul sheet značí zaplacené platby poznámkou „zaplaceno“; ruční zápis je zaplacený vždy
        if e.source == "sheet" && e.note != "zaplaceno" {
            s.unpaid += e.amount;
        }
    }
    s
}

pub fn month_totals(s: &Summary) -> [f64; 12] {
    let mut m = [0.0; 12];
    for row in s.by_cat.values() {
        for (i, v) in row.iter().enumerate() {
            m[i] += v;
        }
    }
    m
}

/// Částka v korunách s mezerou po tisících („12 500 Kč“).
pub fn czk(v: f64) -> String {
    let n = v.round() as i64;
    let digits = n.abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{a0}');
        }
        out.push(ch);
    }
    format!("{}{out}\u{a0}Kč", if n < 0 { "-" } else { "" })
}

/// Řádek ručně zapsaného výdaje z formuláře.
pub fn manual_row(f: &BTreeMap<String, String>, nonce: &str) -> Result<DataFrame> {
    let get = |k: &str| f.get(k).map(|s| s.trim()).unwrap_or("");
    let Ok(date) = NaiveDate::parse_from_str(get("date"), "%Y-%m-%d") else { bail!("chybí datum") };
    let cat = get("category");
    if !MANUAL_CATEGORIES.contains(&cat) {
        bail!("neznámá kategorie");
    }
    let amount: f64 = match get("amount").replace([' ', '\u{a0}'], "").replace(',', ".").parse() {
        Ok(a) if a > 0.0 && a < 10_000_000.0 => a,
        _ => bail!("částka musí být kladné číslo"),
    };
    let note = get("note");
    if note.chars().count() > 200 {
        bail!("poznámka je delší než 200 znaků");
    }
    let ext = format!("{date}:{nonce}");
    Ok(df!(
        "id" => [record_id(ID, &ext)], "athlete_id" => [DEFAULT_ATHLETE], "source" => [ID], "external_id" => [ext],
        "date" => [date.to_string()], "category" => [cat], "amount" => [amount], "currency" => ["CZK"],
        "note" => [(!note.is_empty()).then_some(note)]
    )?)
}

#[derive(serde::Deserialize)]
struct YearQuery {
    rok: Option<i32>,
}

fn table(s: &Summary) -> String {
    let months = month_totals(s);
    let mut b = String::from("<table><tr><th class=\"l\">Kategorie</th>");
    for m in 1..=12 {
        b += &format!("<th>{m}.</th>");
    }
    b += "<th>Celkem</th></tr>";
    let cell = |v: f64| {
        if v == 0.0 {
            "<td class=\"mut\">–</td>".to_string()
        } else {
            format!("<td>{}</td>", czk(v).replace("\u{a0}Kč", ""))
        }
    };
    for (cat, row) in &s.by_cat {
        b += &format!("<tr><td class=\"l\">{}</td>", esc(&label(cat)));
        for v in row {
            b += &cell(*v);
        }
        b += &format!("<td><b>{}</b></td></tr>", czk(row.iter().sum()));
    }
    b += "<tr><th class=\"l\">Celkem</th>";
    for v in months {
        b += &cell(v);
    }
    b + &format!("<th>{}</th></tr></table>", czk(s.total))
}

async fn page(State(rt): State<Arc<Runtime>>, Query(q): Query<YearQuery>) -> Response {
    let ex = match load(&rt) {
        Ok(e) => e,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("Náklady nejdou načíst: {e}")).into_response(),
    };
    let this_year = Local::now().year();
    let mut years: BTreeSet<i32> = ex.iter().map(|e| e.date.year()).collect();
    years.insert(this_year);
    let year = q.rok.filter(|y| years.contains(y)).unwrap_or(this_year);
    let s = summary(&ex, year);

    let mut b = format!("<h2>Náklady {year}</h2><p>");
    for y in &years {
        b += &if *y == year { format!("<b>{y}</b> ") } else { format!("<a href=\"?rok={y}\">{y}</a> ") };
    }
    b += "</p>";
    if s.by_cat.is_empty() {
        b += "<p>Za tento rok žádné výdaje. Platby přicházejí z tabulky trenérky (modul Tabulka), další jde zapsat níž.</p>";
    } else {
        let prev = summary(&ex, year - 1).total;
        b += &format!("<p>Celkem <b>{}</b>", czk(s.total));
        if prev > 0.0 {
            b += &format!(" (loni {})", czk(prev));
        }
        if s.unpaid > 0.0 {
            b += &format!(", z toho nezaplaceno podle tabulky {}", czk(s.unpaid));
        }
        b += ".</p>";
        let labels: Vec<String> = (1..=12).map(|m| format!("{year}-{m:02}")).collect();
        let vals: Vec<Option<f64>> = month_totals(&s).iter().map(|v| Some(*v)).collect();
        b += &bars_svg_titled(&labels, &vals, &format!("Náklady po měsících {year}"));
        b += &table(&s);
    }
    if s.other_currency > 0 {
        b += &format!("<p class=\"mut\">{} výdajů v jiné měně než Kč není v součtech.</p>", s.other_currency);
    }

    b += "<h3>Zapsat výdaj</h3><form method=\"post\"><input type=\"date\" name=\"date\" required value=\"";
    b += &Local::now().date_naive().to_string();
    b += "\"> <select name=\"category\">";
    for c in MANUAL_CATEGORIES {
        b += &format!("<option value=\"{c}\">{}</option>", esc(&label(c)));
    }
    b += "</select> <input name=\"amount\" inputmode=\"decimal\" placeholder=\"Kč\" required size=\"8\"> \
          <input name=\"note\" placeholder=\"poznámka (např. boty)\" maxlength=\"200\"> <button>Uložit</button></form>";

    let own: Vec<&Expense> = ex.iter().filter(|e| e.source == ID && e.date.year() == year).collect();
    if !own.is_empty() {
        b +=
            "<table><tr><th class=\"l\">Datum</th><th class=\"l\">Kategorie</th><th class=\"l\">Poznámka</th><th>Částka</th><th></th></tr>";
        for e in own.iter().rev() {
            b += &format!(
                "<tr><td class=\"l\">{}</td><td class=\"l\">{}</td><td class=\"l\">{}</td><td>{}</td>\
                 <td><form method=\"post\" action=\"/m/costs/{}/smazat\"><button>Smazat</button></form></td></tr>",
                e.date.format("%-d. %-m. %Y"),
                esc(&label(&e.category)),
                esc(&e.note),
                czk(e.amount),
                esc(&urlencode(&e.id))
            );
        }
        b += "</table>";
    }
    b += "<p class=\"mut\">Platby z tabulky trenérky se mění jen v tabulce; tady jde mazat jen ručně zapsané výdaje.</p>";
    rt.page("Náklady", b).into_response()
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|c| match c {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (c as char).to_string(),
            _ => format!("%{c:02X}"),
        })
        .collect()
}

fn err_page(rt: &Runtime, msg: &str) -> Response {
    (StatusCode::BAD_REQUEST, rt.page("Náklady", format!("<p class=\"err\">{}</p><p><a href=\"/m/costs\">Zpět</a></p>", esc(msg))))
        .into_response()
}

#[derive(serde::Serialize)]
pub struct CategoryRow {
    pub key: String,
    pub label: String,
    pub months: [f64; 12],
    pub total: f64,
}

#[derive(serde::Serialize)]
pub struct OwnExpense {
    pub id: String,
    pub date: String,
    pub category: String,
    pub label: String,
    pub amount: f64,
    pub note: String,
}

/// Data stránky pro webovou aplikaci (`GET /m/costs/data?rok=`).
#[derive(serde::Serialize)]
pub struct Data {
    pub year: i32,
    pub years: Vec<i32>,
    pub total: f64,
    pub prev_total: f64,
    pub unpaid: f64,
    pub other_currency: usize,
    pub months: [f64; 12],
    pub categories: Vec<CategoryRow>,
    pub own: Vec<OwnExpense>,
    pub manual_categories: Vec<(&'static str, String)>,
    pub can_write: bool,
}

pub fn data(ex: &[Expense], year: Option<i32>, this_year: i32) -> Data {
    let mut years: BTreeSet<i32> = ex.iter().map(|e| e.date.year()).collect();
    years.insert(this_year);
    let year = year.filter(|y| years.contains(y)).unwrap_or(this_year);
    let s = summary(ex, year);
    Data {
        year,
        years: years.into_iter().collect(),
        total: s.total,
        prev_total: summary(ex, year - 1).total,
        unpaid: s.unpaid,
        other_currency: s.other_currency,
        months: month_totals(&s),
        categories: s
            .by_cat
            .iter()
            .map(|(k, m)| CategoryRow { key: k.clone(), label: label(k), months: *m, total: m.iter().sum() })
            .collect(),
        own: ex
            .iter()
            .filter(|e| e.source == ID && e.date.year() == year)
            .rev()
            .map(|e| OwnExpense {
                id: e.id.clone(),
                date: e.date.to_string(),
                category: e.category.clone(),
                label: label(&e.category),
                amount: e.amount,
                note: e.note.clone(),
            })
            .collect(),
        manual_categories: MANUAL_CATEGORIES.iter().map(|c| (*c, label(c))).collect(),
        can_write: runlab_core::auth::may("costs:write"),
    }
}

async fn data_route(State(rt): State<Arc<Runtime>>, Query(q): Query<YearQuery>) -> Response {
    match load(&rt) {
        Ok(ex) => Json(data(&ex, q.rok, Local::now().year())).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

fn json_err(msg: String) -> Response {
    (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": msg }))).into_response()
}

/// Zápis výdaje z webové aplikace (JSON se stejnými poli jako formulář).
async fn data_create(State(rt): State<Arc<Runtime>>, Json(v): Json<serde_json::Value>) -> Response {
    let f: BTreeMap<String, String> = v
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() })))
                .collect()
        })
        .unwrap_or_default();
    let nonce = format!("{:x}", Local::now().timestamp_nanos_opt().unwrap_or_default());
    match manual_row(&f, &nonce).and_then(|row| rt.store.upsert(&EXPENSES, row)) {
        Ok(_) => {
            audit("costs-create", f.get("category").map(String::as_str).unwrap_or(""));
            StatusCode::CREATED.into_response()
        }
        Err(e) => json_err(e.to_string()),
    }
}

async fn data_delete(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    if !id.starts_with(&format!("{ID}:")) {
        return json_err("Smazat jde jen ručně zapsaný výdaj.".into());
    }
    match rt.store.delete_ids(&EXPENSES, std::slice::from_ref(&id)) {
        Ok(_) => {
            audit("costs-delete", &id);
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

async fn create(State(rt): State<Arc<Runtime>>, Form(f): Form<BTreeMap<String, String>>) -> Response {
    let nonce = format!("{:x}", Local::now().timestamp_nanos_opt().unwrap_or_default());
    let row = match manual_row(&f, &nonce) {
        Ok(r) => r,
        Err(e) => return err_page(&rt, &e.to_string()),
    };
    if let Err(e) = rt.store.upsert(&EXPENSES, row) {
        return (StatusCode::INTERNAL_SERVER_ERROR, format!("Výdaj nejde uložit: {e}")).into_response();
    }
    audit("costs-create", f.get("category").map(String::as_str).unwrap_or(""));
    Redirect::to("/m/costs").into_response()
}

async fn delete(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    // jen vlastní záznamy; platby z tabulky by při dalším importu stejně vznikly znovu
    if !id.starts_with(&format!("{ID}:")) {
        return err_page(&rt, "Smazat jde jen ručně zapsaný výdaj.");
    }
    match rt.store.delete_ids(&EXPENSES, std::slice::from_ref(&id)) {
        Ok(_) => {
            audit("costs-delete", &id);
            Redirect::to("/m/costs").into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("Výdaj nejde smazat: {e}")).into_response(),
    }
}

pub struct Costs;

impl Module for Costs {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn router(&self, rt: Arc<Runtime>) -> Option<Router> {
        Some(
            Router::new()
                .route("/", get(page).post(create))
                .route("/{id}/smazat", post(delete))
                .route("/data", get(data_route).post(data_create))
                .route("/data/{id}", axum::routing::delete(data_delete))
                .with_state(rt),
        )
    }

    fn widgets(&self, rt: &Runtime) -> Vec<Widget> {
        let Ok(ex) = load(rt) else { return vec![] };
        let today = Local::now().date_naive();
        let s = summary(&ex, today.year());
        if s.total == 0.0 {
            return vec![];
        }
        let month = month_totals(&s)[today.month0() as usize];
        vec![Widget {
            title: format!("Náklady {}", today.year()),
            html: format!("<p><b>{}</b> za rok, {} tento měsíc. <a href=\"/m/costs\">Podrobně</a></p>", czk(s.total), czk(month)),
            permission: Some("costs:read"),
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runlab_core::store::Store;

    fn rt(name: &str) -> (Arc<Runtime>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("runlab-costs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rt = Runtime::with_env(Store::open(&dir).unwrap(), vec![Arc::new(Costs)], Box::new(|_| None)).unwrap();
        (rt, dir)
    }

    fn form(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn castky() {
        assert_eq!(czk(0.0), "0\u{a0}Kč");
        assert_eq!(czk(950.4), "950\u{a0}Kč");
        assert_eq!(czk(12500.0), "12\u{a0}500\u{a0}Kč");
        assert_eq!(czk(1234567.0), "1\u{a0}234\u{a0}567\u{a0}Kč");
        assert_eq!(czk(-1500.0), "-1\u{a0}500\u{a0}Kč");
    }

    #[test]
    fn rucni_zapis() {
        let r =
            manual_row(&form(&[("date", "2026-03-14"), ("category", "vybaveni"), ("amount", "3 490,50"), ("note", "boty")]), "a1").unwrap();
        assert_eq!(col_str(&r, "id"), ["costs:2026-03-14:a1"]);
        assert_eq!(col_f64(&r, "amount"), [Some(3490.5)]);
        assert!(manual_row(&form(&[("date", "2026-03-14"), ("category", "plan"), ("amount", "1")]), "x").is_err());
        assert!(manual_row(&form(&[("date", "2026-03-14"), ("category", "jine"), ("amount", "-5")]), "x").is_err());
        assert!(manual_row(&form(&[("date", "14.3."), ("category", "jine"), ("amount", "5")]), "x").is_err());
    }

    #[test]
    fn souhrn_roku() {
        let (rt, dir) = rt("souhrn");
        let sheet = df!(
            "id" => ["sheet:2026-01:plan", "sheet:2026-02:plan", "sheet:2026-02:vyziva", "sheet:2025-12:plan", "sheet:x"],
            "athlete_id" => [1i64; 5], "source" => ["sheet"; 5],
            "date" => [Some("2026-01-01"), Some("2026-02-01"), Some("2026-02-01"), Some("2025-12-01"), None],
            "category" => ["plan", "plan", "vyziva", "plan", "plan"],
            "amount" => [1500.0, 1500.0, 900.0, 1400.0, 5.0],
            "currency" => [Some("CZK"), None, Some("CZK"), Some("CZK"), Some("CZK")],
            "note" => [Some("zaplaceno"), None, Some("zaplaceno"), Some("zaplaceno"), None]
        )
        .unwrap();
        rt.store.upsert(&EXPENSES, sheet).unwrap();
        rt.store
            .upsert(&EXPENSES, manual_row(&form(&[("date", "2026-02-10"), ("category", "startovne"), ("amount", "650")]), "n").unwrap())
            .unwrap();
        let eur = df!("id" => ["costs:e"], "athlete_id" => [1i64], "source" => ["costs"], "date" => ["2026-05-01"],
            "category" => ["startovne"], "amount" => [40.0], "currency" => ["eur"])
        .unwrap();
        rt.store.upsert(&EXPENSES, eur).unwrap();

        let ex = load(&rt).unwrap();
        assert_eq!(ex.len(), 6, "řádek bez data se přeskočí");
        let s = summary(&ex, 2026);
        assert_eq!(s.total, 4550.0);
        assert_eq!(s.unpaid, 1500.0, "únorový plán bez „zaplaceno“");
        assert_eq!(s.other_currency, 1);
        assert_eq!(s.by_cat["plan"][1], 1500.0);
        assert_eq!(month_totals(&s)[1], 3050.0);
        assert_eq!(summary(&ex, 2025).total, 1400.0);
        let d = data(&ex, Some(2026), 2027);
        assert_eq!((d.year, d.years.clone(), d.total, d.prev_total), (2026, vec![2025, 2026, 2027], 4550.0, 1400.0));
        assert_eq!(d.own.len(), 2, "ručně zapsané výdaje roku");
        assert_eq!(d.categories.iter().find(|c| c.key == "plan").map(|c| c.total), Some(3000.0));
        assert_eq!(data(&ex, Some(1990), 2027).year, 2027, "neznámý rok = letošní");

        let w = Costs.widgets(&rt);
        let _ = std::fs::remove_dir_all(dir);
        // widget počítá s dnešním rokem: v testu jen ověří, že nespadne
        assert!(w.len() <= 1);
    }
}
