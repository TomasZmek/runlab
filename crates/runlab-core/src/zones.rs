//! Tepové zóny (#110): pevné hranice z laktátového testu s historií (od kterého dne platí),
//! jinak dopočet z procent maximálního tepu. Uložené v tabulce `profile` pod klíčem `hr_zones`.
use crate::{
    auth::may,
    detail::{max_hr, ZONES},
    runtime::Runtime,
    schema::{DEFAULT_ATHLETE, PROFILE, SOURCE_MANUAL},
    web::col_str,
};
use anyhow::{bail, Result};
use axum::{
    extract::{Path as UrlPath, State},
    http::StatusCode,
    response::{IntoResponse, Json, Response},
    routing::{delete, get},
    Router,
};
use chrono::NaiveDate;
use polars::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Klíč v tabulce `profile`.
pub const KEY: &str = "hr_zones";

/// Zóny z laktátového testu: spodní hranice Z1–Z5 v tepech (rostoucí), volitelně max. tep
/// (horní hranice Z5), aerobní a anaerobní práh (tep a rychlost), kroky testu a poznámka.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct ZoneSet {
    pub from: [f64; 5],
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub lt1: Option<f64>,
    #[serde(default)]
    pub lt2: Option<f64>,
    #[serde(default)]
    pub note: String,
    /// Rychlost na aerobním / anaerobním prahu (km/h).
    #[serde(default)]
    pub lt1_speed: Option<f64>,
    #[serde(default)]
    pub lt2_speed: Option<f64>,
    #[serde(default)]
    pub resting_lactate: Option<f64>,
    /// Kroky testu (laktátová křivka).
    #[serde(default)]
    pub steps: Vec<Step>,
}

/// Krok testu: rychlost (km/h), tep na konci kroku, laktát (mmol/l).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Step {
    pub speed: Option<f64>,
    pub hr: Option<f64>,
    pub lactate: Option<f64>,
}

impl ZoneSet {
    pub fn check(&self) -> Result<()> {
        let ok = |v: f64| (30.0..=250.0).contains(&v);
        if !self.from.iter().all(|v| ok(*v)) {
            bail!("hranice zón musí být tepy mezi 30 a 250");
        }
        if !self.from.windows(2).all(|w| w[0] < w[1]) {
            bail!("hranice zón musí od Z1 do Z5 stoupat");
        }
        if let Some(m) = self.max {
            if !ok(m) || m <= self.from[4] {
                bail!("maximální tep musí být vyšší než začátek Z5");
            }
        }
        for (l, v) in [("LT1", self.lt1), ("LT2", self.lt2)] {
            if v.is_some_and(|v| !ok(v)) {
                bail!("{l} musí být tep mezi 30 a 250");
            }
        }
        if let (Some(a), Some(b)) = (self.lt1, self.lt2) {
            if a >= b {
                bail!("LT1 musí být nižší než LT2");
            }
        }
        if self.steps.len() > 40 {
            bail!("příliš mnoho kroků testu");
        }
        if self.note.chars().count() > 300 {
            bail!("poznámka je delší než 300 znaků");
        }
        Ok(())
    }
}

/// Zóny pro konkrétní den: hranice v tepech (horní u Z5 = max. tep, pokud je znám) a jejich původ.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Resolved {
    pub bounds: Vec<(f64, Option<f64>)>,
    /// Lidský popis původu, např. „laktátový test od 2026-10-01“ nebo „% z nejvyššího naměřeného tepu 192“.
    pub source: String,
    /// `test` (laktátový test) nebo `percent` (dopočet z max. tepu).
    pub kind: &'static str,
    pub lt1: Option<f64>,
    pub lt2: Option<f64>,
}

/// Uložené sady zón, nejnovější první.
pub fn list(rt: &Runtime) -> Result<Vec<(String, ZoneSet)>> {
    let Some(df) = rt.store.read(&PROFILE)? else { return Ok(vec![]) };
    let df = df.lazy().filter(col("key").eq(lit(KEY))).collect()?;
    let (vf, v) = (col_str(&df, "valid_from"), col_str(&df, "value_json"));
    let mut out: Vec<(String, ZoneSet)> =
        (0..df.height()).filter_map(|i| Some((vf[i].clone(), serde_json::from_str(&v[i]).ok()?))).collect();
    out.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(out)
}

/// Tepové údaje v čase: uložené testy a záložní max. tep. Jedno místo, odkud jádro i moduly berou
/// zóny, max. tep a aerobní pásmo pro konkrétní den (načte se jednou, dotazuje se po dnech).
pub struct Timeline {
    /// Testy, nejnovější první.
    tests: Vec<(String, ZoneSet)>,
    /// Max. tep bez testu (nebo u testu bez max.): profil, jinak nejvyšší naměřený, jinak 190.
    fallback: (f64, &'static str),
}

/// Aerobní pásmo tepu pro „tempo na stejném tepu“: `lo` ≤ tep < `hi`.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Band {
    pub lo: f64,
    pub hi: f64,
    /// Lidský popis, např. „Z2 z laktátového testu od 2026-10-01“.
    pub source: String,
}

impl Timeline {
    pub fn load(rt: &Runtime) -> Self {
        Timeline { tests: list(rt).unwrap_or_default(), fallback: max_hr(rt) }
    }

    fn test_at(&self, date: &str) -> Option<&(String, ZoneSet)> {
        self.tests.iter().find(|(vf, _)| vf.as_str() <= date)
    }

    /// Zóny platné v daný den (`YYYY-MM-DD`): poslední test s `valid_from` ≤ den, jinak % z max. tepu.
    pub fn zones(&self, date: &str) -> Resolved {
        if let Some((vf, z)) = self.test_at(date) {
            let bounds = (0..5).map(|i| (z.from[i], if i < 4 { Some(z.from[i + 1]) } else { z.max })).collect();
            return Resolved { bounds, source: format!("laktátový test od {vf}"), kind: "test", lt1: z.lt1, lt2: z.lt2 };
        }
        let (m, src) = self.fallback;
        let bounds = ZONES.iter().map(|(lo, hi)| ((lo * m).round(), Some((hi.min(1.0) * m).round()))).collect();
        Resolved { bounds, source: format!("po 10 % z max. tepu {m:.0} ({src})"), kind: "percent", lt1: None, lt2: None }
    }

    /// Max. tep v daný den a jeho původ: z testu, pokud ho test uvádí, jinak záložní.
    pub fn max_hr(&self, date: &str) -> (f64, String) {
        match self.test_at(date) {
            Some((vf, ZoneSet { max: Some(m), .. })) => (*m, format!("laktátový test od {vf}")),
            _ => (self.fallback.0, self.fallback.1.to_string()),
        }
    }

    /// Aerobní pásmo v daný den: Z2 z testu (pod aerobním prahem), bez testu 70–80 % max. tepu.
    pub fn aerobic(&self, date: &str) -> Band {
        match self.test_at(date) {
            Some((vf, z)) => Band { lo: z.from[1], hi: z.from[2], source: format!("Z2 z laktátového testu od {vf}") },
            None => {
                let (m, src) = self.fallback;
                Band { lo: (0.7 * m).round(), hi: (0.8 * m).round(), source: format!("70–80 % z max. tepu {m:.0} ({src})") }
            }
        }
    }
}

/// Zóny platné v daný den; pro víc dní najednou použij [`Timeline`].
pub fn for_date(rt: &Runtime, date: &str) -> Resolved {
    Timeline::load(rt).zones(date)
}

/// Index zóny pro tep (`None` pod Z1). Horní hranice Z5 se neuplatní: tep nad maximem je pořád Z5.
pub fn zone_of(bounds: &[(f64, Option<f64>)], hr: f64) -> Option<usize> {
    bounds.iter().rposition(|(lo, _)| hr >= *lo)
}

/// Sekundy v jednotlivých zónách z časové řady (`t`, `hr`); vzorek trvá do dalšího (max 30 s).
pub fn seconds(t: &[Option<f64>], hr: &[Option<f64>], bounds: &[(f64, Option<f64>)]) -> [f64; 5] {
    let mut out = [0.0; 5];
    for i in 0..t.len().saturating_sub(1) {
        let (Some(a), Some(b), Some(h)) = (t[i], t[i + 1], hr.get(i).copied().flatten()) else { continue };
        if let Some(z) = zone_of(bounds, h) {
            out[z] += (b - a).clamp(0.0, 30.0);
        }
    }
    out
}

fn date_ok(d: &str) -> Result<()> {
    match NaiveDate::parse_from_str(d, "%Y-%m-%d") {
        Ok(p) if p.to_string() == d => Ok(()),
        _ => bail!("datum musí být ve tvaru RRRR-MM-DD"),
    }
}

/// Uloží sadu zón platnou od daného dne (stejný den = přepíše).
pub fn save(rt: &Runtime, valid_from: &str, z: &ZoneSet) -> Result<()> {
    date_ok(valid_from)?;
    z.check()?;
    let df = df!(
        "athlete_id" => [DEFAULT_ATHLETE], "source" => [SOURCE_MANUAL], "key" => [KEY],
        "valid_from" => [valid_from], "value_json" => [serde_json::to_string(z)?]
    )?;
    rt.store.upsert(&PROFILE, df)?;
    Ok(())
}

/// Smaže sadu zón platnou od daného dne. Vrací, zda nějaká byla.
pub fn remove(rt: &Runtime, valid_from: &str) -> Result<bool> {
    date_ok(valid_from)?;
    if !list(rt)?.iter().any(|(vf, _)| vf == valid_from) {
        return Ok(false);
    }
    let old = col("key").eq(lit(KEY)).and(col("valid_from").eq(lit(valid_from)));
    rt.store.replace(&PROFILE, old, DataFrame::empty_with_schema(&Schema::default()))?;
    Ok(true)
}

// ---------- API ----------

#[derive(Serialize)]
struct Item {
    valid_from: String,
    #[serde(flatten)]
    zones: ZoneSet,
}

#[derive(Serialize)]
struct Overview {
    /// Zóny platné dnes (z testu, nebo dopočtené).
    current: Resolved,
    tests: Vec<Item>,
    can_write: bool,
}

#[derive(Deserialize)]
struct NewSet {
    valid_from: String,
    #[serde(flatten)]
    zones: ZoneSet,
}

fn bad(e: anyhow::Error) -> Response {
    (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": format!("{e:#}") }))).into_response()
}

async fn overview(State(rt): State<Arc<Runtime>>) -> Response {
    let today = chrono::Local::now().date_naive().to_string();
    match list(&rt) {
        Ok(l) => Json(Overview {
            current: for_date(&rt, &today),
            tests: l.into_iter().map(|(valid_from, zones)| Item { valid_from, zones }).collect(),
            can_write: may("plan:write"),
        })
        .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

async fn create(State(rt): State<Arc<Runtime>>, Json(n): Json<NewSet>) -> Response {
    match save(&rt, &n.valid_from, &n.zones) {
        Ok(()) => {
            crate::audit::audit("zony-ulozeny", &n.valid_from);
            StatusCode::CREATED.into_response()
        }
        Err(e) => bad(e),
    }
}

async fn drop_set(State(rt): State<Arc<Runtime>>, UrlPath(vf): UrlPath<String>) -> Response {
    match remove(&rt, &vf) {
        Ok(true) => {
            crate::audit::audit("zony-smazany", &vf);
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => (StatusCode::NOT_FOUND, "zóny neexistují").into_response(),
        Err(e) => bad(e),
    }
}

/// Návrh zón z PDF protokolu laktátového testu (tělo = PDF); nic neukládá, uživatel návrh zkontroluje.
async fn import(body: axum::body::Bytes) -> Response {
    match crate::lactate::pdf_text(&body).and_then(|t| crate::lactate::parse(&t)) {
        Ok(r) => Json(r).into_response(),
        Err(e) => bad(e),
    }
}

/// Největší přijaté PDF.
const MAX_PDF: usize = 10 * 1024 * 1024;

pub fn router(rt: Arc<Runtime>) -> Router {
    Router::new()
        .route("/api/v1/zony", get(overview).post(create))
        .route("/api/v1/zony/import", axum::routing::post(import).layer(axum::extract::DefaultBodyLimit::max(MAX_PDF)))
        .route("/api/v1/zony/{valid_from}", delete(drop_set))
        .with_state(rt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    fn set(from: [f64; 5]) -> ZoneSet {
        ZoneSet { from, max: Some(195.0), lt1: Some(150.0), lt2: Some(172.0), ..Default::default() }
    }

    #[test]
    fn kontrola_hranic() {
        assert!(set([110.0, 140.0, 155.0, 168.0, 178.0]).check().is_ok());
        assert!(set([110.0, 140.0, 140.0, 168.0, 178.0]).check().is_err(), "nestoupají");
        assert!(set([10.0, 140.0, 155.0, 168.0, 178.0]).check().is_err());
        let mut z = set([110.0, 140.0, 155.0, 168.0, 178.0]);
        z.max = Some(170.0);
        assert!(z.check().is_err(), "max pod Z5");
        z.max = None;
        z.lt1 = Some(180.0);
        assert!(z.check().is_err(), "LT1 nad LT2");
    }

    #[test]
    fn zony_podle_dne_a_cas_v_zonach() {
        let dir = std::env::temp_dir().join(format!("runlab-zones-{}", std::process::id()));
        let rt = Runtime::new(Store::open(&dir).unwrap(), vec![]).unwrap();
        // bez testu: % z výchozího odhadu 190
        let r = for_date(&rt, "2026-05-01");
        assert_eq!((r.kind, r.bounds[0]), ("percent", (95.0, Some(114.0))));

        save(&rt, "2026-03-01", &set([110.0, 140.0, 155.0, 168.0, 178.0])).unwrap();
        save(&rt, "2026-09-01", &ZoneSet { max: None, ..set([115.0, 145.0, 158.0, 170.0, 180.0]) }).unwrap();
        assert!(save(&rt, "2026-9-1", &set([115.0, 145.0, 158.0, 170.0, 180.0])).is_err());
        assert_eq!(list(&rt).unwrap().len(), 2);

        assert_eq!(for_date(&rt, "2026-02-28").kind, "percent", "před prvním testem");
        let r = for_date(&rt, "2026-05-01");
        assert_eq!((r.kind, r.source.as_str()), ("test", "laktátový test od 2026-03-01"));
        assert_eq!(r.bounds[1], (140.0, Some(155.0)));
        assert_eq!(r.bounds[4], (178.0, Some(195.0)));
        assert_eq!(for_date(&rt, "2026-09-01").bounds[0].0, 115.0, "platí od svého dne");

        let b = &r.bounds;
        assert_eq!((zone_of(b, 100.0), zone_of(b, 140.0), zone_of(b, 177.9), zone_of(b, 205.0)), (None, Some(1), Some(3), Some(4)));
        let t = [Some(0.0), Some(10.0), Some(20.0), Some(100.0), Some(110.0)];
        let hr = [Some(100.0), Some(145.0), Some(180.0), Some(150.0), None];
        assert_eq!(seconds(&t, &hr, b), [0.0, 20.0, 0.0, 0.0, 30.0], "pod Z1 se nepočítá, mezera nad 30 s se zkrátí");

        let tl = Timeline::load(&rt);
        assert_eq!(tl.max_hr("2026-05-01"), (195.0, "laktátový test od 2026-03-01".to_string()), "max z testu");
        assert_eq!(tl.max_hr("2026-02-01").0, 190.0, "před testem záložní");
        assert_eq!(tl.max_hr("2026-09-02").1, "výchozí odhad", "test bez max.");
        let a = tl.aerobic("2026-05-01");
        assert_eq!((a.lo, a.hi), (140.0, 155.0), "Z2 z testu");
        let a = tl.aerobic("2026-01-01");
        assert_eq!((a.lo, a.hi), (133.0, 152.0), "bez testu 70–80 % z 190");

        assert!(remove(&rt, "2026-09-01").unwrap());
        assert!(!remove(&rt, "2026-09-01").unwrap());
        assert_eq!(for_date(&rt, "2026-10-01").bounds[0].0, 110.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
