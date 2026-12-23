//! Plán pro hodinky (#22): co dnes workflow n8n „plán do Garmin hodinek“ čte z Notion, dává runlab.
//!
//! `GET /api/v1/plan/hodinky?from=YYYY-MM-DD&to=YYYY-MM-DD` (oprávnění `plan:read`) vrací položky plánu
//! s druhem tréninku (stejná pravidla jako workflow tabulka → Notion), dnem podle tabulky (pro ID plánu,
//! kterým n8n pozná už odeslané tréninky) a tepové zóny platné dnes (z laktátového testu, viz `zones`).
//! Převod textu na trénink a zápis do Garminu zůstává v n8n.
use crate::{runtime::Runtime, schema::PLAN_ENTRIES, web::col_str, zones::Timeline};
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Json, Response},
    routing::get,
    Router,
};
use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Malá písmena bez diakritiky.
fn fold(s: &str) -> String {
    const FROM: &str = "áčďéěíňóřšťúůýž";
    const TO: &str = "acdeeinorstuuyz";
    s.to_lowercase().chars().map(|c| FROM.chars().position(|x| x == c).and_then(|i| TO.chars().nth(i)).unwrap_or(c)).collect()
}

/// Druh tréninku z textu plánu; stejná pravidla jako uzel „Nacist tydenni plan“ ve workflow tabulka → Notion.
pub fn kind(text: &str) -> &'static str {
    let t = fold(text);
    let has = |w: &str| t.contains(w);
    let run = has("beh") || has("run");
    if has("veslo") && (has("posil") || has("sila")) {
        "Veslo a síla"
    } else if has("veslo") && !run && !has("rov.") {
        "Veslo"
    } else if (has("posil") || has("sila")) && !run {
        "Síla"
    } else if has("mobilit") {
        "Mobilita"
    } else if ["volno", "odpocinek", "regenerace"].iter().any(|w| t.starts_with(w) && !t[w.len()..].starts_with(|c: char| c.is_alphanumeric())) {
        "Volno"
    } else {
        "Běh"
    }
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub source: String,
    /// Den, kdy se trénink běží (po přesunu v tabulce cílový den).
    pub date: String,
    /// Den podle řádku tabulky (u tabulky trenérky základ ID plánu); u jiných zdrojů = `date`.
    pub original_date: String,
    pub text: String,
    /// Krátký název: text na jednom řádku, nejvýš 130 znaků.
    pub title: String,
    pub kind: &'static str,
    /// `planned` | `modified` | `done` | `skipped`.
    pub status: String,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Zone {
    pub n: usize,
    pub low: f64,
    pub high: f64,
}

#[derive(Serialize)]
pub struct WatchPlan {
    pub items: Vec<Item>,
    pub zones: Vec<Zone>,
    pub zones_source: String,
}

/// Položky plánu ve dnech `from`–`to` (včetně), seřazené podle data.
pub fn items(rt: &Runtime, from: &str, to: &str) -> anyhow::Result<Vec<Item>> {
    let Some(df) = rt.store.read(&PLAN_ENTRIES)? else { return Ok(vec![]) };
    let (id, src, ext, date, text, st) =
        (col_str(&df, "id"), col_str(&df, "source"), col_str(&df, "external_id"), col_str(&df, "date"), col_str(&df, "text"), col_str(&df, "status"));
    let mut out: Vec<Item> = (0..df.height())
        .filter(|&i| !text[i].trim().is_empty() && date[i].as_str() >= from && date[i].get(..10).is_some_and(|d| d <= to))
        .map(|i| {
            let d = date[i].get(..10).unwrap_or("").to_string();
            let original = if NaiveDate::parse_from_str(&ext[i], "%Y-%m-%d").is_ok() { ext[i].clone() } else { d.clone() };
            let t = text[i].trim().to_string();
            Item {
                id: id[i].clone(),
                source: src[i].clone(),
                original_date: original,
                title: t.replace('\n', " / ").chars().take(130).collect(),
                kind: kind(&t),
                status: if st[i].is_empty() { "planned".into() } else { st[i].clone() },
                text: t,
                date: d,
            }
        })
        .collect();
    out.sort_by(|a, b| a.date.cmp(&b.date).then(a.id.cmp(&b.id)));
    Ok(out)
}

/// Zóny platné v daný den ve tvaru, který n8n používá pro cíle tepu (Z5 do max. tepu, jinak do 220).
pub fn zones(tl: &Timeline, date: &str) -> (Vec<Zone>, String) {
    let r = tl.zones(date);
    let z = r
        .bounds
        .iter()
        .enumerate()
        .map(|(i, (lo, hi))| {
            let high = match (i, hi) {
                (4, Some(m)) => *m,
                (4, None) => 220.0,
                (_, Some(next)) => next - 1.0,
                (_, None) => 220.0,
            };
            Zone { n: i + 1, low: *lo, high }
        })
        .collect();
    (z, r.source)
}

#[derive(Deserialize)]
struct Range {
    from: Option<String>,
    to: Option<String>,
}

async fn watch_plan(State(rt): State<Arc<Runtime>>, Query(q): Query<Range>) -> Response {
    let today = Local::now().date_naive();
    let day = |s: Option<String>, def: NaiveDate| match s {
        None => Ok(def),
        Some(s) => NaiveDate::parse_from_str(&s, "%Y-%m-%d").map_err(|_| format!("neplatné datum {s} (RRRR-MM-DD)")),
    };
    let (from, to) = match (day(q.from, today), day(q.to, today + chrono::Duration::days(13))) {
        (Ok(f), Ok(t)) if f <= t && (t - f).num_days() <= 120 => (f, t),
        (Ok(_), Ok(_)) => return (StatusCode::BAD_REQUEST, Json(serde_json::json!({"error": "rozsah from–to nejvýš 120 dní"}))).into_response(),
        (Err(e), _) | (_, Err(e)) => return (StatusCode::BAD_REQUEST, Json(serde_json::json!({"error": e}))).into_response(),
    };
    match items(&rt, &from.to_string(), &to.to_string()) {
        Ok(items) => {
            let (zones, zones_source) = zones(&Timeline::load(&rt), &today.to_string());
            Json(WatchPlan { items, zones, zones_source }).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

pub fn router(rt: Arc<Runtime>) -> Router {
    Router::new().route("/api/v1/plan/hodinky", get(watch_plan)).with_state(rt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{schema::DEFAULT_ATHLETE, store::Store, zones::ZoneSet};
    use polars::prelude::*;

    #[test]
    fn druh_treninku() {
        assert_eq!(kind("R2km, intervaly 6x1km (@5:45), V2km"), "Běh");
        assert_eq!(kind("Veslo 30 min + posilování"), "Veslo a síla");
        assert_eq!(kind("Veslo 40 min"), "Veslo");
        assert_eq!(kind("Posilování celé tělo"), "Síla");
        assert_eq!(kind("Volný běh 6km + posilování"), "Běh");
        assert_eq!(kind("Mobilita 20 min"), "Mobilita");
        assert_eq!(kind("Volno"), "Volno");
        assert_eq!(kind("Volný běh 8km"), "Běh", "„volný“ není volno");
    }

    #[test]
    fn plan_a_zony() {
        let dir = std::env::temp_dir().join(format!("runlab-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rt = Runtime::new(Store::open(&dir).unwrap(), vec![]).unwrap();
        rt.store
            .upsert(
                &PLAN_ENTRIES,
                df!("id" => ["sheet:2027-01-05", "sheet:2027-01-06", "manual:a1", "sheet:2027-02-01"],
                    "athlete_id" => [DEFAULT_ATHLETE; 4], "source" => ["sheet", "sheet", "manual", "sheet"],
                    "external_id" => ["2027-01-05", "2027-01-06", "a1", "2027-02-01"],
                    "date" => ["2027-01-07", "2027-01-06", "2027-01-06", "2027-02-01"],
                    "text" => ["Intervaly 6x1km\nV2km", "Posilování", "Volný běh 5km", "mimo rozsah"],
                    "status" => ["planned", "planned", "", "planned"])
                .unwrap(),
            )
            .unwrap();
        let it = items(&rt, "2027-01-01", "2027-01-14").unwrap();
        assert_eq!(it.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["manual:a1", "sheet:2027-01-06", "sheet:2027-01-05"]);
        let moved = &it[2];
        assert_eq!((moved.date.as_str(), moved.original_date.as_str()), ("2027-01-07", "2027-01-05"), "přesun: běží se jindy, ID podle tabulky");
        assert_eq!(moved.title, "Intervaly 6x1km / V2km");
        assert_eq!((it[0].original_date.as_str(), it[0].status.as_str(), it[0].kind), ("2027-01-06", "planned", "Běh"));
        assert_eq!(it[1].kind, "Síla");

        crate::zones::save(&rt, "2026-12-02", &ZoneSet { from: [110.0, 131.0, 144.0, 154.0, 160.0], ..Default::default() }).unwrap();
        let (z, src) = zones(&Timeline::load(&rt), "2027-01-01");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(z[0], Zone { n: 1, low: 110.0, high: 130.0 });
        assert_eq!(z[3], Zone { n: 4, low: 154.0, high: 159.0 });
        assert_eq!(z[4], Zone { n: 5, low: 160.0, high: 220.0 }, "test bez max. tepu");
        assert_eq!(src, "laktátový test od 2026-12-02");
    }
}
