//! Modul `energy` (#342): denní energetický výdej.
//!
//! Vedle čísel z Garminu počítá vlastní odhad, protože hodinky aktivní kalorie spíš nadhodnocují
//! (studie FIU 2026 v PLOS One: typicky o 15–25 %, s vyšším podílem tuku víc):
//! - BMR: Katch-McArdle z hmotnosti bez tuku (modul Tělo), jinak Mifflin-St Jeor z profilu, jinak Garmin.
//! - Běh: čistý výdej podle váhy a vzdálenosti (zhruba 1 kcal na kg a km, skoro nezávisle na tempu)
//!   plus práce do kopce; spolehlivější než odhad hodinek z tepu.
//! - Ostatní tréninky a pohyb mimo trénink: aktivní kalorie z Garminu se srážkou z nastavení.
//! - Termický efekt jídla: 10 % výdeje.
//!
//! Průměry se počítají jen ze dní, kdy byly hodinky nasazené skoro celý den (`worn_s`, #341).
//! Kalibrace podle váhy a příjmu (milník 4) srážku později nahradí osobním faktorem.
use anyhow::Result;
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Json, Response},
    routing::get,
    Router,
};
use chrono::{Datelike, Duration, Local, NaiveDate};
use peaka_core::{
    athlete,
    health::by_trust,
    module::{Capability, ConfigField, Manifest, Module, NavEntry, NavPlace},
    runtime::Runtime,
    schema::{ACTIVITIES, BODY_COMPOSITION, HEALTH_DAILY},
    web::{col_f64, col_str},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

pub const ID: &str = "energy";

static MANIFEST: Manifest = Manifest {
    id: ID,
    name: peaka_core::tr!("Energie"),
    description: peaka_core::tr!("Denní energetický výdej: čísla z Garminu a vlastní odhad Peaky (běh podle váhy a km, BMR z tělesného složení, srážka aktivních kalorií)."),
    version: 1,
    capabilities: &[Capability::View],
    config: &[
        ConfigField {
            key: "active_correction",
            label: peaka_core::tr!("Srážka aktivních kalorií Garminu v % (hodinky je spíš nadhodnocují)"),
            env: "ENERGY_ACTIVE_CORRECTION",
            secret: false,
            required: false,
            default: Some("15"),
        },
        ConfigField {
            key: "goal",
            label: peaka_core::tr!("Cíl jídelníčku: maintain (udržet), lose_mild (mírně hubnout), lose (hubnout), gain (nabírat svaly), weight (cílová váha); volí se v Jídelníčku"),
            env: "ENERGY_GOAL",
            secret: false,
            required: false,
            default: None,
        },
        ConfigField {
            key: "meal_split",
            label: peaka_core::tr!("Rozdělení dne do jídel v % (snídaně, oběd, večeře, svačiny)"),
            env: "ENERGY_MEAL_SPLIT",
            secret: false,
            required: false,
            default: Some("25,35,30,10"),
        },
        ConfigField {
            key: "target_kg",
            label: peaka_core::tr!("Cílová váha v kg (cíl weight)"),
            env: "ENERGY_TARGET_KG",
            secret: false,
            required: false,
            default: None,
        },
        ConfigField {
            key: "target_date",
            label: peaka_core::tr!("Termín cílové váhy (RRRR-MM-DD), prázdné = podle tempa"),
            env: "ENERGY_TARGET_DATE",
            secret: false,
            required: false,
            default: None,
        },
        ConfigField {
            key: "pace",
            label: peaka_core::tr!("Tempo k cílové váze: gentle, moderate, fast"),
            env: "ENERGY_PACE",
            secret: false,
            required: false,
            default: Some("gentle"),
        },
    ],
    permissions: &["energy:read"],
    nav: &[NavEntry { label: peaka_core::tr!("Energie"), path: "", place: NavPlace::Analysis, icon: "flame" }],
    default_enabled: true,
};

/// Den se počítá do průměrů, když byly hodinky nasazené aspoň tolik (20 h).
pub const FULL_DAY_S: f64 = 20.0 * 3600.0;
/// Čistý výdej běhu v kcal na kg a km.
pub const RUN_KCAL_KG_KM: f64 = 1.0;
/// Práce do kopce: kg × m × g / (účinnost 0,25 × 4184 J/kcal) ≈ 0,0094 kcal na kg a metr stoupání.
pub const CLIMB_KCAL_KG_M: f64 = 9.81 / (0.25 * 4184.0);
/// Termický efekt jídla (podíl výdeje).
pub const TEF: f64 = 0.10;
pub const DEFAULT_DAYS: i64 = 28;
/// Z kolika posledních dní se počítá základ předpovědi.
pub const BASELINE_DAYS: i64 = 28;
/// Na kolik dní dopředu předpověď.
pub const FORECAST_DAYS: i64 = 7;

pub mod forecast;
pub mod goal;

fn date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()
}

fn r0(v: f64) -> f64 {
    v.round()
}

pub fn is_run(sport: &str) -> bool {
    sport.contains("running")
}

/// Bazální metabolismus a jak byl spočítaný.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Bmr {
    pub kcal: f64,
    /// `katch` (hmotnost bez tuku), `mifflin` (váha, výška, věk, pohlaví), `garmin`
    pub method: &'static str,
}

/// Katch-McArdle z hmotnosti bez tuku.
pub fn katch(lean_kg: f64) -> f64 {
    370.0 + 21.6 * lean_kg
}

/// Mifflin-St Jeor; bez známého pohlaví průměr mužského a ženského vzorce.
pub fn mifflin(kg: f64, cm: f64, age: f64, gender: Option<&str>) -> f64 {
    let s = match gender {
        Some("male") => 5.0,
        Some("female") => -161.0,
        _ => -78.0,
    };
    10.0 * kg + 6.25 * cm - 5.0 * age + s
}

/// Čistý výdej běhu podle váhy, vzdálenosti a stoupání.
pub fn run_kcal(kg: f64, km: f64, climb_m: f64) -> f64 {
    kg * km * RUN_KCAL_KG_KM + kg * climb_m.max(0.0) * CLIMB_KCAL_KG_M
}

/// Aktivita pro výpočet.
#[derive(Debug, Clone, PartialEq)]
pub struct Act {
    pub date: NaiveDate,
    pub sport: String,
    pub dist_m: f64,
    pub dur_s: f64,
    pub climb_m: f64,
    /// kalorie aktivity z Garminu (celkové, včetně bazálních za dobu aktivity)
    pub kcal: Option<f64>,
}

/// Denní údaje z Garminu.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GarminDay {
    pub total: Option<f64>,
    pub active: Option<f64>,
    pub bmr: Option<f64>,
    pub worn_s: Option<f64>,
}

/// Vstupy, které se mění pomalu: váha a tělesné složení k datu, profil.
#[derive(Debug, Clone, Default)]
pub struct Body {
    /// (datum, kg) vzestupně
    pub weight: Vec<(NaiveDate, f64)>,
    /// (datum, hmotnost bez tuku v kg) vzestupně
    pub lean: Vec<(NaiveDate, f64)>,
    pub height_cm: Option<f64>,
    pub birth: Option<NaiveDate>,
    pub gender: Option<String>,
    /// váha z profilu, když žádné vážení není
    pub profile_kg: Option<f64>,
    /// obvyklé bazální kcal podle Garminu (pro dny a předpověď bez údaje z Garminu)
    pub garmin_bmr: Option<f64>,
}

fn at(v: &[(NaiveDate, f64)], d: NaiveDate) -> Option<f64> {
    v.iter().rev().find(|(x, _)| *x <= d).map(|(_, k)| *k).or_else(|| v.first().map(|(_, k)| *k))
}

impl Body {
    pub fn kg(&self, d: NaiveDate) -> Option<f64> {
        at(&self.weight, d).or(self.profile_kg)
    }

    pub fn bmr(&self, d: NaiveDate, garmin: Option<f64>) -> Option<Bmr> {
        if let Some(l) = at(&self.lean, d) {
            return Some(Bmr { kcal: katch(l), method: "katch" });
        }
        if let (Some(kg), Some(cm), Some(b)) = (self.kg(d), self.height_cm, self.birth) {
            let age = (d - b).num_days() as f64 / 365.25;
            return Some(Bmr { kcal: mifflin(kg, cm, age, self.gender.as_deref()), method: "mifflin" });
        }
        garmin.or(self.garmin_bmr).map(|kcal| Bmr { kcal, method: "garmin" })
    }
}

/// Výdej jednoho dne.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Day {
    pub date: String,
    /// Garmin: celkové, aktivní, bazální; hodiny nošení; celý den s hodinkami
    pub garmin_total: Option<f64>,
    pub garmin_active: Option<f64>,
    pub garmin_bmr: Option<f64>,
    pub worn_h: Option<f64>,
    pub full_day: bool,
    /// Peaka: bazální, pohyb mimo trénink, tréninky, termický efekt jídla, celkem
    pub bmr: Option<f64>,
    pub bmr_method: Option<&'static str>,
    pub neat: Option<f64>,
    pub exercise: f64,
    pub tef: Option<f64>,
    pub total: Option<f64>,
    /// z toho běh spočítaný podle váhy a km
    pub run: f64,
    /// pohyb mimo trénink odhadnutý z běžného dne (Garmin za den nic nedal)
    pub neat_estimated: bool,
    pub workouts: usize,
}

/// Výdej dne podle Garminu a Peaky. `correction` = srážka aktivních kalorií (0,15 = −15 %).
pub fn day(d: NaiveDate, g: GarminDay, acts: &[&Act], body: &Body, correction: f64) -> Day {
    let keep = 1.0 - correction.clamp(0.0, 0.9);
    let bmr = body.bmr(d, g.bmr);
    let kg = body.kg(d);
    // bazální za sekundu podle Garminu (ten je v jeho kaloriích aktivity), jinak podle Peaky
    let bmr_s = g.bmr.or(bmr.map(|b| b.kcal)).unwrap_or(0.0) / 86_400.0;
    let (mut exercise, mut run, mut garmin_acts) = (0.0, 0.0, 0.0);
    for a in acts {
        let active = a.kcal.map(|k| (k - bmr_s * a.dur_s).max(0.0));
        garmin_acts += active.unwrap_or(0.0);
        match kg {
            Some(kg) if is_run(&a.sport) && a.dist_m > 0.0 => {
                let k = run_kcal(kg, a.dist_m / 1000.0, a.climb_m);
                run += k;
                exercise += k;
            }
            _ => exercise += active.unwrap_or(0.0) * keep,
        }
    }
    let neat = g.active.map(|act| (act - garmin_acts).max(0.0) * keep);
    let base = bmr.zip(neat).map(|(b, n)| b.kcal + n + exercise);
    Day {
        date: d.to_string(),
        garmin_total: g.total.map(r0),
        garmin_active: g.active.map(r0),
        garmin_bmr: g.bmr.map(r0),
        worn_h: g.worn_s.map(|s| (s / 360.0).round() / 10.0),
        full_day: g.worn_s.is_some_and(|s| s >= FULL_DAY_S),
        bmr: bmr.map(|b| r0(b.kcal)),
        bmr_method: bmr.map(|b| b.method),
        neat: neat.map(r0),
        exercise: r0(exercise),
        tef: base.map(|b| r0(b * TEF)),
        total: base.map(|b| r0(b * (1.0 + TEF))),
        run: r0(run),
        workouts: acts.len(),
        neat_estimated: false,
    }
}

/// Průměry za dny s hodinkami celý den.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Averages {
    pub full_days: usize,
    pub garmin_total: Option<f64>,
    pub total: Option<f64>,
    pub bmr: Option<f64>,
    pub neat: Option<f64>,
    pub exercise: Option<f64>,
    /// rozdíl Peaky proti Garminu v %
    pub diff_pct: Option<f64>,
}

pub fn averages(days: &[Day]) -> Averages {
    let full: Vec<&Day> = days.iter().filter(|d| d.full_day && d.total.is_some() && d.garmin_total.is_some()).collect();
    let avg = |f: &dyn Fn(&Day) -> Option<f64>| {
        let v: Vec<f64> = full.iter().filter_map(|d| f(d)).collect();
        (!v.is_empty()).then(|| r0(v.iter().sum::<f64>() / v.len() as f64))
    };
    let (g, t) = (avg(&|d| d.garmin_total), avg(&|d| d.total));
    Averages {
        full_days: full.len(),
        garmin_total: g,
        total: t,
        bmr: avg(&|d| d.bmr),
        neat: avg(&|d| d.neat),
        exercise: avg(&|d| Some(d.exercise)),
        diff_pct: g.zip(t).filter(|(g, _)| *g > 0.0).map(|(g, t)| ((t - g) / g * 1000.0).round() / 10.0),
    }
}

#[derive(Debug, Serialize)]
pub struct Data {
    pub days: Vec<Day>,
    pub averages: Averages,
    /// předpověď na příštích 7 dní podle plánu (#343)
    pub forecast: Vec<forecast::Forecast>,
    /// očekávaný výdej za celý dnešek podle plánu a běžného dne (cíl v jídelníčku, #345)
    pub today: forecast::Forecast,
    pub baseline: forecast::Baseline,
    /// průměr předpovědi na den
    pub forecast_avg: Option<f64>,
    /// srážka aktivních kalorií v %
    pub correction_pct: f64,
    pub weight_kg: Option<f64>,
}

/// Srážka z nastavení modulu v % (0–50), jinak výchozí 15.
pub fn correction_pct(rt: &Runtime) -> f64 {
    rt.config(ID).get("active_correction").and_then(|v| v.trim().replace(',', ".").parse::<f64>().ok()).filter(|v| (0.0..=50.0).contains(v)).unwrap_or(15.0)
}

fn garmin_days(rt: &Runtime) -> Result<HashMap<NaiveDate, GarminDay>> {
    let mut out = HashMap::new();
    let Some(df) = rt.store.read(&HEALTH_DAILY)? else { return Ok(out) };
    let trust = rt.trust();
    let df = by_trust(&df, &trust.iter().map(String::as_str).collect::<Vec<_>>())?;
    let cols = |c: &str| if df.column(c).is_ok() { col_f64(&df, c) } else { vec![None; df.height()] };
    let (t, a, b, w) = (cols("kcal_total"), cols("kcal_active"), cols("kcal_bmr"), cols("worn_s"));
    for (i, d) in col_str(&df, "date").iter().enumerate() {
        if let Some(d) = date(d) {
            out.insert(d, GarminDay { total: t[i], active: a[i], bmr: b[i], worn_s: w[i] });
        }
    }
    Ok(out)
}

pub fn activities(rt: &Runtime, from: NaiveDate, to: NaiveDate) -> Result<Vec<Act>> {
    let Some(df) = rt.store.read(&ACTIVITIES)? else { return Ok(vec![]) };
    let (d, ty) = (col_str(&df, "date"), col_str(&df, "type"));
    let (dist, dur, el, kc) = (col_f64(&df, "distance_m"), col_f64(&df, "duration_s"), col_f64(&df, "elevation_m"), col_f64(&df, "kcal"));
    Ok((0..df.height())
        .filter_map(|i| {
            let day = date(&d[i]).filter(|x| *x >= from && *x <= to)?;
            Some(Act { date: day, sport: ty[i].clone(), dist_m: dist[i].unwrap_or(0.0), dur_s: dur[i].unwrap_or(0.0), climb_m: el[i].unwrap_or(0.0), kcal: kc[i] })
        })
        .collect())
}

pub fn body(rt: &Runtime) -> Result<Body> {
    let mut b = Body::default();
    for w in peaka_core::weight::all(rt)? {
        if let Some(d) = date(&w.date) {
            b.weight.push((d, w.kg));
        }
    }
    b.weight.sort_by_key(|x| x.0);
    if let Some(df) = rt.store.read(&BODY_COMPOSITION)? {
        for (d, l) in col_str(&df, "date").iter().zip(col_f64(&df, "lean_mass_kg")) {
            if let (Some(d), Some(l)) = (date(d), l.filter(|l| (20.0..=150.0).contains(l))) {
                b.lean.push((d, l));
            }
        }
        b.lean.sort_by_key(|x| x.0);
    }
    let p = athlete::resolve(rt)?;
    b.height_cm = p.num("height_cm");
    b.birth = p.text("birth_date").and_then(date);
    b.gender = p.text("gender").map(str::to_string);
    b.profile_kg = p.num("weight_kg");
    Ok(b)
}

/// Výdej za `days` dní končících dnem `to`.
pub fn data(rt: &Runtime, to: NaiveDate, days: i64) -> Result<Data> {
    // základ předpovědi vždy aspoň z 28 dní, kcal/min sportů z 90 dní
    let hist = days.max(BASELINE_DAYS);
    let from = to - Duration::days(hist - 1);
    let g = garmin_days(rt)?;
    let acts = activities(rt, to - Duration::days(89).max(Duration::days(hist - 1)), to)?;
    let mut body = body(rt)?;
    let mut bmrs: Vec<f64> = g.iter().filter(|(d, _)| **d <= to && **d > to - Duration::days(90)).filter_map(|(_, x)| x.bmr).collect();
    bmrs.sort_by(f64::total_cmp);
    body.garmin_bmr = bmrs.get(bmrs.len() / 2).copied();
    let corr = correction_pct(rt);
    let mut by_day: BTreeMap<NaiveDate, Vec<&Act>> = BTreeMap::new();
    for a in &acts {
        by_day.entry(a.date).or_default().push(a);
    }
    let mut out: Vec<Day> = (0..hist)
        .map(|i| from + Duration::days(i))
        .map(|d| day(d, g.get(&d).copied().unwrap_or_default(), by_day.get(&d).map_or(&[][..], |v| v), &body, corr / 100.0))
        .collect();
    let recent: Vec<Act> = acts.iter().filter(|a| a.date > to - Duration::days(BASELINE_DAYS)).cloned().collect();
    let base = forecast::baseline(&out[out.len() - BASELINE_DAYS as usize..], &recent);
    // minulé dny bez denního souhrnu Garminu (hodinky nenabité, výpadek synchronizace): běžný pohyb ze základu
    for x in out.iter_mut().filter(|x| x.neat.is_none() && x.bmr.is_some()) {
        let Some(d) = date(&x.date).filter(|d| *d < to) else { continue };
        if let Some(n) = if forecast::weekend(d) { base.neat_weekend } else { base.neat_weekday } {
            let b = x.bmr.unwrap_or(0.0) + n + x.exercise;
            (x.neat, x.tef, x.total, x.neat_estimated) = (Some(n), Some(r0(b * TEF)), Some(r0(b * (1.0 + TEF))), true);
        }
    }
    let keep = 1.0 - corr / 100.0;
    let plans = planned(rt, to)?;
    let fc: Vec<forecast::Forecast> = (1..=FORECAST_DAYS)
        .map(|i| to + Duration::days(i))
        .map(|d| forecast::forecast_day(d, plans.get(&d).map_or(&[][..], |v| v), &body, &base, &acts, keep))
        .collect();
    let today = forecast::forecast_day(to, plans.get(&to).map_or(&[][..], |v| v), &body, &base, &acts, keep);
    let totals: Vec<f64> = fc.iter().filter_map(|f| f.total).collect();
    let forecast_avg = (totals.len() == fc.len() && !totals.is_empty()).then(|| (totals.iter().sum::<f64>() / totals.len() as f64).round());
    out.drain(..(hist - days) as usize);
    Ok(Data { averages: averages(&out), days: out, forecast: fc, today, baseline: base, forecast_avg, correction_pct: corr, weight_kg: body.kg(to) })
}

/// Plánované tréninky na příštích 7 dní z kalendáře jádra (km a minuty z převedeného tréninku).
pub fn planned(rt: &Runtime, today: NaiveDate) -> Result<BTreeMap<NaiveDate, Vec<forecast::Planned>>> {
    let mut out: BTreeMap<NaiveDate, Vec<forecast::Planned>> = BTreeMap::new();
    let last = today + Duration::days(FORECAST_DAYS);
    let mut month = today.with_day(1).unwrap_or(today);
    while month <= last {
        let m = peaka_core::calendar_api::build(rt, month, today)?;
        for day in m.weeks.iter().flat_map(|w| &w.days) {
            let Some(d) = date(&day.date).filter(|d| *d >= today && *d <= last) else { continue };
            if out.contains_key(&d) && !day.in_month {
                continue;
            }
            let v: Vec<forecast::Planned> = day
                .plans
                .iter()
                .filter(|p| p.state == "planned" && !peaka_core::calendar::no_training(p.kind))
                .map(|p| {
                    let w = p.workout.as_ref().filter(|w| w.status == "ok");
                    forecast::Planned { text: p.text.clone(), kind: p.kind, km: w.and_then(|w| w.km), min: w.and_then(|w| w.min) }
                })
                .collect();
            out.insert(d, v);
        }
        month = (month + Duration::days(32)).with_day(1).unwrap_or(last);
    }
    Ok(out)
}

#[derive(Deserialize)]
struct Q {
    days: Option<i64>,
}

async fn data_route(State(rt): State<Arc<Runtime>>, Query(q): Query<Q>) -> Response {
    let days = q.days.unwrap_or(DEFAULT_DAYS).clamp(1, 366);
    match data(&rt, Local::now().date_naive(), days) {
        Ok(d) => Json(d).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct GoalQ {
    date: Option<String>,
}

async fn goal_get(State(rt): State<Arc<Runtime>>, Query(q): Query<GoalQ>) -> Response {
    let today = Local::now().date_naive();
    let d = match q.date.as_deref() {
        None => today,
        Some(s) => match date(s) {
            Some(d) => d,
            None => return (StatusCode::BAD_REQUEST, peaka_core::tr!("neplatné datum")).into_response(),
        },
    };
    match goal::build(&rt, d, today) {
        Ok(g) => Json(g).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct GoalIn {
    /// `maintain` | `lose_mild` | `lose` | `gain` | `weight`, prázdné = zrušit cíl
    goal: Option<String>,
    /// čtyři podíly v % (snídaně, oběd, večeře, svačiny)
    split: Option<[f64; 4]>,
    /// chybějící váha zadaná přímo v Jídelníčku: dnešní ruční vážení
    kg: Option<f64>,
    /// cílová váha, termín (RRRR-MM-DD, prázdný = podle tempa) a tempo (#391)
    target_kg: Option<f64>,
    target_date: Option<String>,
    pace: Option<String>,
}

async fn goal_put(State(rt): State<Arc<Runtime>>, Json(inp): Json<GoalIn>) -> Response {
    if !peaka_core::auth::may("food:write") {
        return (StatusCode::FORBIDDEN, peaka_core::tr!("chybí oprávnění k zápisu jídelníčku")).into_response();
    }
    let mut v = BTreeMap::new();
    if let Some(g) = inp.goal.as_deref().map(str::trim) {
        if !g.is_empty() && !goal::GOALS.contains(&g) {
            return (StatusCode::BAD_REQUEST, peaka_core::tr!("neznámý cíl")).into_response();
        }
        v.insert("goal".to_string(), g.to_string());
    }
    if let Some(s) = inp.split {
        let sum: f64 = s.iter().sum();
        if s.iter().any(|x| !(0.0..=100.0).contains(x)) || (sum - 100.0).abs() > 0.5 {
            return (StatusCode::BAD_REQUEST, peaka_core::tr!("rozdělení jídel musí dát dohromady 100 %")).into_response();
        }
        v.insert("meal_split".to_string(), s.iter().map(|x| x.round().to_string()).collect::<Vec<_>>().join(","));
    }
    if let Some(t) = inp.target_kg {
        if !(30.0..=250.0).contains(&t) {
            return (StatusCode::BAD_REQUEST, peaka_core::tr!("cílová váha musí být 30 až 250 kg")).into_response();
        }
        v.insert("target_kg".to_string(), format!("{}", (t * 10.0).round() / 10.0));
    }
    if let Some(d) = inp.target_date.as_deref().map(str::trim) {
        if !d.is_empty() && date(d).is_none_or(|x| x <= Local::now().date_naive()) {
            return (StatusCode::BAD_REQUEST, peaka_core::tr!("termín musí být datum v budoucnu")).into_response();
        }
        v.insert("target_date".to_string(), d.to_string());
    }
    if let Some(p) = inp.pace.as_deref().map(str::trim) {
        if !goal::PACES.iter().any(|x| x.0 == p) {
            return (StatusCode::BAD_REQUEST, peaka_core::tr!("neznámé tempo")).into_response();
        }
        v.insert("pace".to_string(), p.to_string());
    }
    if inp.goal.as_deref().map(str::trim) == Some("weight") && inp.target_kg.is_none() && goal::target_kg(&rt).is_none() {
        return (StatusCode::BAD_REQUEST, peaka_core::tr!("k cíli zadej cílovou váhu")).into_response();
    }
    if let Some(kg) = inp.kg {
        let now = Local::now();
        let row = peaka_core::weight::manual_row(&now.date_naive().to_string(), &now.format("%H:%M").to_string(), kg).and_then(|r| rt.store.upsert(&peaka_core::schema::WEIGHT, r));
        if let Err(e) = row {
            return (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response();
        }
    }
    if !v.is_empty() {
        if let Err(e) = rt.set_config(ID, &v) {
            return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response();
        }
    }
    match goal::build(&rt, Local::now().date_naive(), Local::now().date_naive()) {
        Ok(g) => Json(g).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

pub struct Energy;

impl Module for Energy {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn router(&self, rt: Arc<Runtime>) -> Option<Router> {
        Some(Router::new().route("/data", get(data_route)).route("/cil", get(goal_get).put(goal_put)).with_state(rt))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(n: i64) -> NaiveDate {
        NaiveDate::from_ymd_opt(2027, 3, 1).unwrap() + Duration::days(n)
    }

    #[test]
    fn vzorce() {
        assert_eq!(katch(60.0), 370.0 + 1296.0);
        assert_eq!(mifflin(75.0, 180.0, 40.0, Some("male")), 750.0 + 1125.0 - 200.0 + 5.0);
        assert_eq!(mifflin(75.0, 180.0, 40.0, None), 750.0 + 1125.0 - 200.0 - 78.0);
        // 10 km, 75 kg, 100 m stoupání: 750 + ~70
        let k = run_kcal(75.0, 10.0, 100.0);
        assert!((k - 820.3).abs() < 0.5, "{k}");
    }

    #[test]
    fn bmr_podle_dostupnych_dat() {
        let mut b = Body { weight: vec![(d(0), 75.0)], height_cm: Some(180.0), birth: NaiveDate::from_ymd_opt(1987, 3, 1), ..Default::default() };
        assert_eq!(b.bmr(d(5), Some(1800.0)).unwrap().method, "mifflin");
        b.lean.push((d(3), 62.0));
        assert_eq!(b.bmr(d(5), Some(1800.0)), Some(Bmr { kcal: katch(62.0), method: "katch" }));
        let empty = Body::default();
        assert_eq!(empty.bmr(d(5), Some(1800.0)).unwrap().method, "garmin");
        assert!(empty.bmr(d(5), None).is_none());
        // váha k datu: poslední vážení do toho dne
        let w = Body { weight: vec![(d(0), 76.0), (d(10), 74.0)], ..Default::default() };
        assert_eq!((w.kg(d(5)), w.kg(d(12))), (Some(76.0), Some(74.0)));
    }

    #[test]
    fn den_s_behem() {
        let body = Body { lean: vec![(d(0), 62.0)], weight: vec![(d(0), 75.0)], ..Default::default() };
        // Garmin: bazální 1800, aktivní 1500, z toho běh 10 km s 900 kcal celkem za hodinu
        let g = GarminDay { total: Some(3300.0), active: Some(1500.0), bmr: Some(1800.0), worn_s: Some(86_000.0) };
        let run = Act { date: d(1), sport: "running".into(), dist_m: 10_000.0, dur_s: 3600.0, climb_m: 0.0, kcal: Some(900.0) };
        let x = day(d(1), g, &[&run], &body, 0.15);
        // aktivní z běhu podle Garminu = 900 − 75 bazálních; mimo trénink 1500 − 825 = 675, po srážce 573,75
        assert_eq!((x.run, x.exercise, x.neat), (750.0, 750.0, Some(574.0)));
        assert_eq!(x.bmr, Some(r0(katch(62.0))));
        let base = katch(62.0) + 573.75 + 750.0;
        assert_eq!(x.total, Some(r0(base * 1.1)));
        assert!(x.full_day && x.worn_h == Some(23.9));
        // jiný sport: aktivní kalorie Garminu se srážkou
        let bike = Act { sport: "cycling".into(), ..run.clone() };
        assert_eq!(day(d(1), g, &[&bike], &body, 0.15).exercise, r0(825.0 * 0.85));
        // bez váhy běh jako ostatní
        assert_eq!(day(d(1), g, &[&run], &Body::default(), 0.0).run, 0.0);
    }

    #[test]
    fn prumery_jen_z_celych_dnu() {
        let body = Body { lean: vec![(d(0), 62.0)], ..Default::default() };
        let full = GarminDay { total: Some(3000.0), active: Some(1000.0), bmr: Some(2000.0), worn_s: Some(86_400.0) };
        let half = GarminDay { worn_s: Some(40_000.0), ..full };
        let days = vec![day(d(0), full, &[], &body, 0.15), day(d(1), half, &[], &body, 0.15), day(d(2), GarminDay::default(), &[], &body, 0.15)];
        let a = averages(&days);
        assert_eq!((a.full_days, a.garmin_total), (1, Some(3000.0)));
        assert!(a.diff_pct.unwrap() < 0.0, "{a:?}");
    }

    #[test]
    fn data_z_tabulek() {
        use peaka_core::{schema::DEFAULT_ATHLETE, store::Store};
        use polars::prelude::*;
        let dir = std::env::temp_dir().join(format!("peaka-energy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let env = |k: &str| (k == "ENERGY_ACTIVE_CORRECTION").then(|| "20".to_string());
        let rt = Runtime::with_env(Store::open(&dir).unwrap(), vec![Arc::new(Energy)], Box::new(env)).unwrap();
        let h = df!("athlete_id" => [DEFAULT_ATHLETE; 2], "source" => ["garmin-bridge"; 2], "date" => ["2027-03-01", "2027-03-02"],
            "kcal_total" => [Some(3000.0), Some(2600.0)], "kcal_active" => [Some(1100.0), Some(700.0)], "kcal_bmr" => [Some(1900.0), Some(1900.0)],
            "worn_s" => [Some(86_400.0), Some(30_000.0)]).unwrap();
        rt.store.upsert(&HEALTH_DAILY, h).unwrap();
        let a = df!("id" => ["g:1"], "athlete_id" => [DEFAULT_ATHLETE], "source" => ["garmin-bridge"], "external_id" => ["1"],
            "date" => ["2027-03-01"], "type" => ["running"], "distance_m" => [8000.0], "duration_s" => [2700.0], "elevation_m" => [50.0], "kcal" => [700.0]).unwrap();
        rt.store.upsert(&ACTIVITIES, a).unwrap();
        rt.store.upsert(&peaka_core::schema::WEIGHT, peaka_core::weight::manual_row("2027-02-20", "07:00", 74.0).unwrap()).unwrap();
        let x = data(&rt, d(1), 3).unwrap();
        assert_eq!(x.correction_pct, 20.0);
        assert_eq!(x.days.len(), 3);
        let first = &x.days[1];
        assert_eq!((first.date.as_str(), first.run, first.bmr_method), ("2027-03-01", r0(run_kcal(74.0, 8.0, 50.0)), Some("garmin")));
        assert!(first.full_day && !x.days[2].full_day);
        assert_eq!(x.averages.full_days, 1);
        assert_eq!(x.weight_kg, Some(74.0));
        // minulý den bez souhrnu Garminu: pohyb z běžného dne (jediný celý den, všední 1100 − 700 z běhu… se srážkou)
        let gap = &x.days[0];
        assert!(gap.neat_estimated && gap.total.is_some() && gap.garmin_total.is_none(), "{gap:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
