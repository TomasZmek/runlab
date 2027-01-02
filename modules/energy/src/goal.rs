//! Cíl a doporučený příjem dne (#352).
//!
//! Cíl si volí uživatel (udržet, hubnout mírně nebo víc, nabírat svaly); bez něj se nic nedoporučuje.
//! - Energie: výdej dne (Peaka, u dneška odhad celého dne podle plánu) ± úprava podle cíle. V den s tréninkem
//!   aspoň 90 minut se deficit půlí, aby trénink nebyl bez energie.
//! - Sacharidy v g na kg váhy podle délky tréninku dne (Burke, Jeukendrup, pozice AND/DC/ACSM 2016):
//!   klid 3–5, do hodiny 5–7, 1–3 h 6–10 g/kg; bereme střed pásma.
//! - Bílkoviny 1,7 g/kg, při hubnutí a nabírání 2,0 g/kg (zachování a stavba svalů).
//! - Tuky zbytek energie, aspoň 20 % kcal; když se nevejdou, ubere se sacharidů.
//! - Bez váhy se cíle nepočítají (`needs_weight`), web si o váhu řekne.
//! - Jídla: pevné rozdělení dne z nastavení (výchozí snídaně 25 %, oběd 35 %, večeře 30 %, svačiny 10 %).
//! - Cílová váha (#391, cíl `weight`): tempo v % tělesné váhy týdně (hubnutí 0,5 / 0,75 / 1 %, nabírání
//!   0,25 / 0,35 / 0,5 %; Garthe 2011, Roberts, Helms a kol. 2020: pomalejší úbytek lépe chrání svaly), nebo
//!   z termínu; rychlejší termín se označí a tempo se omezí na nejvyšší rozumné. Denní deficit z tempa
//!   (≈ 7 700 kcal na kg), nejvýš 25 % výdeje (přebytek 15 %), v den dlouhého tréninku poloviční.
use crate::{activities, data, forecast::PlanKcal, Data, ID};
use anyhow::Result;
use chrono::NaiveDate;
use peaka_core::runtime::Runtime;
use serde::Serialize;

pub const GOALS: &[&str] = &["maintain", "lose_mild", "lose", "gain", "weight"];
/// Tempa k cílové váze: (klíč, % váhy týdně při hubnutí, při nabírání).
pub const PACES: &[(&str, f64, f64)] = &[("gentle", 0.5, 0.25), ("moderate", 0.75, 0.35), ("fast", 1.0, 0.5)];
/// Energie na kg tělesné hmotnosti (tuková tkáň).
pub const KCAL_PER_KG: f64 = 7700.0;
/// Nejvyšší deficit a přebytek proti výdeji dne.
pub const MAX_DEFICIT: f64 = 0.25;
pub const MAX_SURPLUS: f64 = 0.15;
/// Rozdíl od cílové váhy, pod kterým je cíl splněný.
pub const REACHED_KG: f64 = 0.3;
pub const MEALS: &[&str] = &["breakfast", "lunch", "dinner", "snack"];
pub const DEFAULT_SPLIT: [f64; 4] = [25.0, 35.0, 30.0, 10.0];
/// Od kolika minut tréninku se deficit půlí.
pub const HEAVY_MIN: f64 = 90.0;
/// Nejmenší podíl tuků na energii.
pub const FAT_MIN: f64 = 0.20;

/// Úprava energie proti výdeji podle cíle (podíl).
pub fn adjust(goal: &str, minutes: f64) -> f64 {
    let a = match goal {
        "lose_mild" => -0.10,
        "lose" => -0.20,
        "gain" => 0.10,
        _ => 0.0,
    };
    if a < 0.0 && minutes >= HEAVY_MIN {
        a / 2.0
    } else {
        a
    }
}

/// Zátěž dne a sacharidy v g/kg podle minut tréninku.
pub fn carbs_gkg(minutes: f64) -> (&'static str, f64) {
    match minutes {
        m if m < 20.0 => ("rest", 3.5),
        m if m < 45.0 => ("light", 4.5),
        m if m < 75.0 => ("moderate", 6.0),
        m if m < 120.0 => ("high", 7.0),
        m if m < 180.0 => ("very_high", 8.0),
        _ => ("extreme", 9.0),
    }
}

pub fn protein_gkg(goal: &str) -> f64 {
    if goal == "maintain" {
        1.7
    } else {
        2.0
    }
}

/// Rozdělení dne do jídel z nastavení („25,35,30,10“); neplatné = výchozí. Vrací podíly se součtem 100.
pub fn split(s: Option<&str>) -> [f64; 4] {
    let v: Vec<f64> = s.unwrap_or("").split([',', ';', ' ']).filter(|x| !x.is_empty()).filter_map(|x| x.trim().parse::<f64>().ok()).collect();
    if v.len() != 4 || v.iter().any(|x| !(0.0..=100.0).contains(x)) {
        return DEFAULT_SPLIT;
    }
    let sum: f64 = v.iter().sum();
    if sum <= 0.0 {
        return DEFAULT_SPLIT;
    }
    [v[0] / sum * 100.0, v[1] / sum * 100.0, v[2] / sum * 100.0, v[3] / sum * 100.0]
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MealTarget {
    pub meal: &'static str,
    pub pct: f64,
    pub kcal: f64,
    pub protein: f64,
    pub carbs: f64,
    pub fat: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Target {
    pub kcal: f64,
    pub protein: f64,
    pub carbs: f64,
    pub fat: f64,
    /// g na kg váhy
    pub protein_gkg: f64,
    pub carbs_gkg: f64,
    /// úprava proti výdeji v % (−20 … +10)
    pub adjust_pct: f64,
    pub meals: Vec<MealTarget>,
}

fn r0(v: f64) -> f64 {
    v.round()
}

fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// Cíle dne z výdeje, cíle, minut tréninku a váhy.
pub fn target(burn: f64, goal: &str, minutes: f64, kg: f64, split: [f64; 4]) -> Target {
    target_adj(burn, goal, adjust(goal, minutes), minutes, kg, split)
}

/// Cíle dne s danou úpravou energie (`adj`, podíl výdeje); `goal` určuje bílkoviny.
pub fn target_adj(burn: f64, goal: &str, adj: f64, minutes: f64, kg: f64, split: [f64; 4]) -> Target {
    let kcal = burn * (1.0 + adj);
    let pg = protein_gkg(goal);
    let protein = kg * pg;
    let mut carbs = kg * carbs_gkg(minutes).1;
    let mut fat = (kcal - 4.0 * protein - 4.0 * carbs) / 9.0;
    let fmin = kcal * FAT_MIN / 9.0;
    if fat < fmin {
        fat = fmin;
        carbs = ((kcal - 4.0 * protein - 9.0 * fat) / 4.0).max(0.0);
    }
    let meals = MEALS
        .iter()
        .zip(split)
        .map(|(m, pct)| {
            let k = pct / 100.0;
            MealTarget { meal: m, pct: r0(pct), kcal: r0(kcal * k), protein: r0(protein * k), carbs: r0(carbs * k), fat: r0(fat * k) }
        })
        .collect();
    Target { kcal: r0(kcal), protein: r0(protein), carbs: r0(carbs), fat: r0(fat), protein_gkg: pg, carbs_gkg: r1(carbs / kg), adjust_pct: r0(adj * 100.0), meals }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WeightPlan {
    pub target_kg: f64,
    /// výchozí váha plánu: průměr vážení za posledních 7 dní, jinak poslední
    pub now_kg: f64,
    /// `lose` | `gain` | `reached`
    pub direction: &'static str,
    pub left_kg: f64,
    /// zvolené tempo (`gentle` | `moderate` | `fast`), u termínu to, ze kterého se počítá omezení
    pub pace: &'static str,
    pub weekly_kg: f64,
    pub weekly_pct: f64,
    /// denní rozdíl proti výdeji v kcal (záporný = deficit)
    pub daily_kcal: f64,
    /// odhad dosažení při tomto tempu
    pub eta: Option<String>,
    pub target_date: Option<String>,
    /// termín by vyžadoval tempo nad rozumnou hranici: počítá se s ní a `earliest` je nejbližší reálný termín
    pub too_fast: bool,
    pub earliest: Option<String>,
    /// skutečné tempo z vážení za poslední 4 týdny (kg za týden), když je z čeho
    pub trend_weekly_kg: Option<f64>,
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn pace_of(p: &str) -> (&'static str, f64, f64) {
    PACES.iter().copied().find(|x| x.0 == p).unwrap_or(PACES[0])
}

/// Plán k cílové váze z výchozí váhy, tempa a případného termínu.
pub fn weight_plan(now_kg: f64, target_kg: f64, pace: &str, target_date: Option<NaiveDate>, today: NaiveDate) -> WeightPlan {
    let diff = target_kg - now_kg;
    let (pace, lose_pct, gain_pct) = pace_of(pace);
    let direction = if diff.abs() < REACHED_KG { "reached" } else if diff < 0.0 { "lose" } else { "gain" };
    let max_pct = if direction == "gain" { PACES[2].2 } else { PACES[2].1 };
    let left = diff.abs();
    let mut weekly = now_kg * if direction == "gain" { gain_pct } else { lose_pct } / 100.0;
    let (mut too_fast, mut earliest) = (false, None);
    let date = |weeks: f64| (today + chrono::Duration::days((weeks * 7.0).ceil() as i64)).to_string();
    if let (Some(d), false) = (target_date, direction == "reached") {
        let weeks = (d - today).num_days() as f64 / 7.0;
        let max = now_kg * max_pct / 100.0;
        let need = if weeks > 0.0 { left / weeks } else { f64::INFINITY };
        if need > max {
            too_fast = true;
            weekly = max;
            earliest = Some(date(left / max));
        } else {
            weekly = need;
        }
    }
    if direction == "reached" {
        weekly = 0.0;
    }
    let sign = if direction == "lose" { -1.0 } else { 1.0 };
    WeightPlan {
        target_kg: r1(target_kg),
        now_kg: r1(now_kg),
        direction,
        left_kg: r1(left),
        pace,
        weekly_kg: r2(weekly),
        weekly_pct: r2(weekly / now_kg * 100.0),
        daily_kcal: r0(sign * weekly * KCAL_PER_KG / 7.0),
        eta: (weekly > 0.0).then(|| date(left / weekly)),
        target_date: target_date.map(|d| d.to_string()),
        too_fast,
        earliest,
        trend_weekly_kg: None,
    }
}

/// Úprava energie dne k cílové váze: denní rozdíl jako podíl výdeje, omezený, v den dlouhého tréninku poloviční deficit.
pub fn plan_adjust(p: &WeightPlan, burn: f64, minutes: f64) -> f64 {
    if burn <= 0.0 {
        return 0.0;
    }
    let a = (p.daily_kcal / burn).clamp(-MAX_DEFICIT, MAX_SURPLUS);
    if a < 0.0 && minutes >= HEAVY_MIN {
        a / 2.0
    } else {
        a
    }
}

/// Výchozí váha (průměr vážení za 7 dní do `d`) a tempo z vážení za 4 týdny (sklon přímky, kg/týden),
/// když jsou aspoň 3 vážení přes 10 dní.
pub fn weight_trend(w: &[(NaiveDate, f64)], d: NaiveDate) -> (Option<f64>, Option<f64>) {
    let last = |days: i64| -> Vec<(f64, f64)> { w.iter().filter(|(x, _)| *x <= d && (d - *x).num_days() < days).map(|(x, k)| (-((d - *x).num_days() as f64), *k)).collect() };
    let week = last(7);
    let avg = (!week.is_empty()).then(|| week.iter().map(|x| x.1).sum::<f64>() / week.len() as f64);
    let m = last(28);
    let span = m.iter().map(|x| x.0).fold(0.0f64, f64::min).abs();
    let slope = (m.len() >= 3 && span >= 10.0).then(|| {
        let n = m.len() as f64;
        let (mx, my) = (m.iter().map(|x| x.0).sum::<f64>() / n, m.iter().map(|x| x.1).sum::<f64>() / n);
        let (num, den) = m.iter().fold((0.0, 0.0), |(a, b), (x, y)| (a + (x - mx) * (y - my), b + (x - mx).powi(2)));
        r2(num / den * 7.0)
    });
    (avg, slope)
}

/// Minuty plánovaného tréninku: zadané minuty, jinak km obvyklým tempem.
pub fn plan_min(p: &PlanKcal, pace_s_km: f64) -> f64 {
    p.min.or_else(|| p.km.map(|km| km * pace_s_km / 60.0)).unwrap_or(0.0)
}

#[derive(Debug, Serialize)]
pub struct DayGoal {
    pub date: String,
    /// zvolený cíl, bez něj `null` (web nabídne výběr)
    pub goal: Option<String>,
    /// rozdělení dne do jídel v %
    pub split: [f64; 4],
    /// výdej dne; `forecast` = odhad (dnešek, příští dny)
    pub burn: Option<f64>,
    pub forecast: bool,
    /// minuty tréninku dne (hotové + zbývající plán) a zátěž
    pub minutes: f64,
    pub load: &'static str,
    pub weight_kg: Option<f64>,
    /// cíl je zvolený, ale váha chybí: web nabídne její zadání
    pub needs_weight: bool,
    pub target: Option<Target>,
    /// plán k cílové váze (cíl `weight`)
    pub plan: Option<WeightPlan>,
}

fn burn_of(d: &Data, date: NaiveDate, today: NaiveDate) -> (Option<f64>, bool, Vec<PlanKcal>) {
    let key = date.to_string();
    if date > today {
        return d.forecast.iter().find(|f| f.date == key).map_or((None, true, vec![]), |f| (f.total, true, f.plans.clone()));
    }
    let past = d.days.iter().find(|x| x.date == key).and_then(|x| x.total.or(x.garmin_total));
    if date == today {
        let t = match (d.today.total, past) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        return (t, true, d.today.plans.clone());
    }
    (past, false, vec![])
}

/// Cílová váha z nastavení (30–250 kg).
pub fn target_kg(rt: &Runtime) -> Option<f64> {
    rt.config(ID).get("target_kg").and_then(|v| v.trim().replace(',', ".").parse::<f64>().ok()).filter(|k| (30.0..=250.0).contains(k))
}

pub fn goal_of(rt: &Runtime) -> Option<String> {
    rt.config(ID).get("goal").map(str::trim).filter(|g| GOALS.contains(g)).map(str::to_string)
}

/// Cíl dne `date` (dnes `today`).
pub fn build(rt: &Runtime, date: NaiveDate, today: NaiveDate) -> Result<DayGoal> {
    let goal = goal_of(rt);
    let cfg = rt.config(ID);
    let sp = split(cfg.get("meal_split"));
    let back = (today - date).num_days();
    let d = data(rt, today, (back + 1).clamp(1, 366))?;
    let (burn, forecast, plans) = if back > 365 { (None, false, vec![]) } else { burn_of(&d, date, today) };
    let pace = d.baseline.run_pace.unwrap_or(360.0);
    let done: f64 = if date <= today { activities(rt, date, date)?.iter().map(|a| a.dur_s / 60.0).sum() } else { 0.0 };
    let minutes = (done + plans.iter().map(|p| plan_min(p, pace)).sum::<f64>()).round();
    let body = crate::body(rt)?;
    let kg = body.kg(date).filter(|k| (25.0..=250.0).contains(k));
    let needs_weight = goal.is_some() && kg.is_none();
    // plán k cílové váze se počítá od dneška, platí i pro ostatní dny
    let plan = match (goal.as_deref(), target_kg(rt), body.kg(today).filter(|k| (25.0..=250.0).contains(k))) {
        (Some("weight"), Some(t), Some(latest)) => {
            let (avg, trend) = weight_trend(&body.weight, today);
            let td = cfg.get("target_date").and_then(crate::date).filter(|d| *d > today);
            let mut p = weight_plan(avg.unwrap_or(latest), t, cfg.get("pace").unwrap_or("gentle"), td, today);
            p.trend_weekly_kg = trend;
            Some(p)
        }
        _ => None,
    };
    let target = match (goal.as_deref(), burn, kg) {
        (Some("weight"), Some(b), Some(kg)) => plan.as_ref().map(|p| {
            let g = match p.direction {
                "lose" => "lose",
                "gain" => "gain",
                _ => "maintain",
            };
            target_adj(b, g, plan_adjust(p, b, minutes), minutes, kg, sp)
        }),
        (Some(g), Some(b), Some(kg)) => Some(target(b, g, minutes, kg, sp)),
        _ => None,
    };
    Ok(DayGoal { date: date.to_string(), goal, split: sp.map(r0), burn, forecast, minutes, load: carbs_gkg(minutes).0, weight_kg: kg.map(r1), needs_weight, target, plan })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rozdeleni_dne() {
        assert_eq!(split(None), DEFAULT_SPLIT);
        assert_eq!(split(Some("20, 40, 30, 10")), [20.0, 40.0, 30.0, 10.0]);
        assert_eq!(split(Some("1,1,1,1")), [25.0; 4]);
        assert_eq!(split(Some("50,50")), DEFAULT_SPLIT);
        assert_eq!(split(Some("a,b,c,d")), DEFAULT_SPLIT);
        assert_eq!(split(Some("0,0,0,0")), DEFAULT_SPLIT);
    }

    #[test]
    fn zatez_a_uprava() {
        assert_eq!(carbs_gkg(0.0), ("rest", 3.5));
        assert_eq!(carbs_gkg(60.0), ("moderate", 6.0));
        assert_eq!(carbs_gkg(150.0), ("very_high", 8.0));
        assert_eq!(adjust("lose", 30.0), -0.20);
        // těžký trénink: poloviční deficit, přebytek zůstává
        assert_eq!(adjust("lose", 100.0), -0.10);
        assert_eq!(adjust("gain", 100.0), 0.10);
        assert_eq!(adjust("maintain", 0.0), 0.0);
    }

    #[test]
    fn cile_dne() {
        // udržet, 70 kg, hodina běhu, výdej 3000: B 119, S 420, T zbytek
        let t = target(3000.0, "maintain", 60.0, 70.0, DEFAULT_SPLIT);
        assert_eq!((t.kcal, t.protein, t.carbs), (3000.0, 119.0, 420.0));
        assert_eq!(t.fat, ((3000.0 - 4.0 * 119.0 - 4.0 * 420.0) / 9.0f64).round());
        assert_eq!(t.meals[0], MealTarget { meal: "breakfast", pct: 25.0, kcal: 750.0, protein: 30.0, carbs: 105.0, fat: ((3000.0 - 4.0 * 119.0 - 4.0 * 420.0) / 9.0 * 0.25f64).round() });
        assert_eq!(t.meals.iter().map(|m| m.kcal).sum::<f64>(), 3000.0);
        // hubnout v klidový den: 2000 kcal, tuky by vyšly pod 20 % → aspoň 20 %, sacharidů méně
        let l = target(2500.0, "lose", 0.0, 80.0, DEFAULT_SPLIT);
        assert_eq!((l.kcal, l.protein, l.adjust_pct), (2000.0, 160.0, -20.0));
        assert_eq!(l.fat, (2000.0 * 0.2 / 9.0f64).round());
        assert!(l.carbs < 80.0 * 3.5, "{l:?}");
        assert_eq!(l.carbs, ((2000.0 - 640.0 - 400.0) / 4.0f64).round());
        // nabírat: +10 %, bílkoviny 2 g/kg
        let n = target(2000.0, "gain", 0.0, 70.0, DEFAULT_SPLIT);
        assert_eq!((n.kcal, n.protein, n.protein_gkg, n.carbs_gkg), (2200.0, 140.0, 2.0, 3.5));
    }

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn plan_k_cilove_vaze() {
        let today = d("2027-01-04");
        // 80 → 74 kg mírně: 0,5 % = 0,4 kg/týden, deficit 440 kcal, 15 týdnů
        let p = weight_plan(80.0, 74.0, "gentle", None, today);
        assert_eq!((p.direction, p.left_kg, p.weekly_kg, p.weekly_pct, p.daily_kcal), ("lose", 6.0, 0.4, 0.5, -440.0));
        assert_eq!(p.eta.as_deref(), Some("2027-04-19"));
        assert!(!p.too_fast && p.earliest.is_none());
        // termín za 20 týdnů stačí 0,3 kg/týden
        let t = weight_plan(80.0, 74.0, "gentle", Some(d("2027-05-24")), today);
        assert_eq!((t.weekly_kg, t.too_fast, t.eta.as_deref()), (0.3, false, Some("2027-05-24")));
        // termín za 4 týdny je moc rychlý: nejvýš 1 % (0,8 kg/týden), nejbližší reálný termín
        let f = weight_plan(80.0, 74.0, "gentle", Some(d("2027-02-01")), today);
        assert_eq!((f.weekly_kg, f.too_fast, f.earliest.as_deref(), f.daily_kcal), (0.8, true, Some("2027-02-26"), -880.0));
        // nabírání pomaleji, splněný cíl bez tempa
        let g = weight_plan(70.0, 73.0, "moderate", None, today);
        assert_eq!((g.direction, g.weekly_kg, g.daily_kcal), ("gain", 0.25, 270.0));
        let r = weight_plan(74.2, 74.0, "fast", None, today);
        assert_eq!((r.direction, r.weekly_kg, r.daily_kcal, r.eta), ("reached", 0.0, 0.0, None));
        // úprava dne: omezená na 25 % výdeje, v den dlouhého tréninku poloviční
        assert_eq!(plan_adjust(&p, 2200.0, 30.0), -0.2);
        assert_eq!(plan_adjust(&f, 2000.0, 30.0), -0.25);
        assert_eq!(plan_adjust(&f, 2000.0, 120.0), -0.125);
        assert_eq!(plan_adjust(&g, 2700.0, 120.0), 0.1);
        let c = target_adj(2200.0, "lose", plan_adjust(&p, 2200.0, 30.0), 30.0, 80.0, DEFAULT_SPLIT);
        assert_eq!((c.kcal, c.adjust_pct, c.protein), (1760.0, -20.0, 160.0));
    }

    #[test]
    fn trend_vazeni() {
        let today = d("2027-01-28");
        // každý 4. den o 0,2 kg méně: −0,35 kg/týden; průměr za 7 dní ze dvou posledních
        let w: Vec<(NaiveDate, f64)> = (0..7).map(|i| (d("2027-01-04") + chrono::Duration::days(i * 4), 80.0 - 0.2 * i as f64)).collect();
        let (avg, slope) = weight_trend(&w, today);
        assert_eq!(slope, Some(-0.35));
        assert!((avg.unwrap() - 78.9).abs() < 1e-9, "{avg:?}");
        assert_eq!(weight_trend(&w[5..], today), (Some(78.9), None), "málo vážení na tempo");
        assert_eq!(weight_trend(&[], today), (None, None));
    }
}
