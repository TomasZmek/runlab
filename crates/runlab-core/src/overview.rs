//! Data přehledu pro webovou aplikaci (`GET /api/v1/prehled`): dnešní plán, týden plán proti
//! skutečnosti, objem po týdnech, zdraví, nejbližší závod, poslední aktivity a karty modulů.

use crate::{
    activities,
    calendar::{self, Act, Plan},
    health,
    module::Card,
    runtime::Runtime,
    schema::{ACTIVITIES, HEALTH_DAILY},
    web::{col_f64, col_str},
};
use anyhow::Result;
use chrono::{Datelike, Duration, NaiveDate};
use polars::prelude::*;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

/// Kolik týdnů objemu vrací přehled (graf si vybere posledních 8, 16 nebo 52).
pub const VOLUME_WEEKS: usize = 52;

#[derive(Serialize, Debug)]
pub struct Overview {
    pub today: String,
    pub week: Week,
    pub volume: Vec<WeekVolume>,
    pub health: Health,
    pub next_race: Option<Race>,
    pub recent: Vec<Activity>,
    pub cards: Vec<Card>,
    pub watch: Watch,
}

/// Kolik dní dopředu přehled hlídá tréninky do hodinek (od zítřka, jako odesílání v modulu Garmin).
pub const WATCH_DAYS: i64 = 13;

/// Tréninky do hodinek na příští dny (#137): souhrn a co potřebuje pozornost.
#[derive(Serialize, Debug, Default, PartialEq)]
pub struct Watch {
    pub from: String,
    pub to: String,
    /// Běžecké položky plánu v období.
    pub runs: usize,
    /// Odeslané do hodinek.
    pub sent: usize,
    /// Nasucho: runlab ukázal, co by poslal, ale nezapsal.
    pub pending: usize,
    pub issues: Vec<WatchIssue>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct WatchIssue {
    pub date: String,
    pub plan_id: String,
    pub text: String,
    /// `review` (převod nerozumí zápisu) | `failed` (odeslání selhalo)
    pub kind: &'static str,
    pub reason: Option<String>,
}

#[derive(Serialize, Debug)]
pub struct Week {
    pub from: String,
    pub to: String,
    pub days: Vec<Day>,
    pub km: f64,
    pub moving_s: f64,
    pub prev_moving_s: f64,
    pub planned: usize,
    pub done: usize,
}

#[derive(Serialize, Debug)]
pub struct Day {
    pub date: String,
    pub plans: Vec<PlanItem>,
    /// Aktivity dne, které nepatří k žádné položce plánu.
    pub extra: Vec<ActRef>,
}

#[derive(Serialize, Debug)]
pub struct PlanItem {
    pub id: String,
    pub text: String,
    pub status: String,
    pub kind: &'static str,
    pub activity: Option<ActRef>,
}

#[derive(Serialize, Debug, Clone)]
pub struct ActRef {
    pub id: String,
    pub name: String,
    pub km: Option<f64>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct WeekVolume {
    pub week: String,
    /// Pondělí týdne.
    pub start: String,
    pub km: f64,
    pub hours: f64,
    pub runs: u32,
}

/// Poslední hodnota a průměry za 7 a 28 dní.
#[derive(Serialize, Debug, Default, PartialEq)]
pub struct Metric {
    pub last: Option<f64>,
    pub last_date: Option<String>,
    pub avg7: Option<f64>,
    pub avg28: Option<f64>,
}

#[derive(Serialize, Debug, Default)]
pub struct Health {
    pub hrv: Metric,
    pub rhr: Metric,
    pub sleep_s: Metric,
    pub body_battery: Metric,
}

#[derive(Serialize, Debug)]
pub struct Race {
    pub name: String,
    pub date: String,
    pub days: i64,
    pub distance_m: Option<f64>,
    pub goal_time_s: Option<f64>,
}

#[derive(Serialize, Debug)]
pub struct Activity {
    pub id: String,
    pub name: String,
    pub start: String,
    pub date: String,
    #[serde(rename = "type")]
    pub typ: String,
    pub distance_m: Option<f64>,
    pub duration_s: Option<f64>,
    pub avg_speed: Option<f64>,
    pub avg_hr: Option<f64>,
    /// Text položky plánu, ke které aktivita patří (stejný den), jinak `None`.
    pub plan: Option<String>,
}

fn monday(d: NaiveDate) -> NaiveDate {
    d - Duration::days(d.weekday().num_days_from_monday() as i64)
}

pub fn week_key(d: NaiveDate) -> String {
    let w = d.iso_week();
    format!("{}-W{:02}", w.year(), w.week())
}

/// Posledních `n` týdnů končících týdnem dne `today`, i týdny bez běhu (0 km).
pub fn fill_weeks(vol: &DataFrame, today: NaiveDate, n: usize) -> Vec<WeekVolume> {
    let (wk, km, h, runs) = (col_str(vol, "week"), col_f64(vol, "km"), col_f64(vol, "hours"), col_f64(vol, "runs"));
    let by: HashMap<&str, usize> = wk.iter().enumerate().map(|(i, w)| (w.as_str(), i)).collect();
    let last = monday(today);
    (0..n)
        .rev()
        .map(|back| {
            let start = last - Duration::weeks(back as i64);
            let key = week_key(start);
            let i = by.get(key.as_str()).copied();
            let get = |v: &[Option<f64>]| i.and_then(|i| v[i]).unwrap_or(0.0);
            WeekVolume { start: start.to_string(), km: get(&km), hours: get(&h), runs: get(&runs) as u32, week: key }
        })
        .collect()
}

/// Průměr hodnot ve dnech `(end - days, end]`.
fn window(series: &BTreeMap<NaiveDate, f64>, end: NaiveDate, days: i64) -> Option<f64> {
    let v: Vec<f64> = series.range(end - Duration::days(days - 1)..=end).map(|(_, v)| *v).collect();
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

pub fn metric(series: &BTreeMap<NaiveDate, f64>, today: NaiveDate) -> Metric {
    let last = series.range(..=today).next_back();
    Metric {
        last: last.map(|(_, v)| *v),
        last_date: last.map(|(d, _)| d.to_string()),
        avg7: window(series, today, 7),
        avg28: window(series, today, 28),
    }
}

fn series(df: &DataFrame, name: &str) -> BTreeMap<NaiveDate, f64> {
    let (d, v) = (col_str(df, "date"), col_f64(df, name));
    d.iter().zip(v).filter_map(|(d, v)| Some((d.parse().ok()?, v?))).collect()
}

/// Týden od pondělí: položky plánu s napárovanou aktivitou a aktivity mimo plán.
pub fn build_week(plans: &[Plan], acts: &[Act], from: NaiveDate) -> Vec<Day> {
    let paired = calendar::pair(plans, acts);
    let by_id: HashMap<&str, &Act> = acts.iter().map(|a| (a.id.as_str(), a)).collect();
    let r = |a: &Act| ActRef { id: a.id.clone(), name: a.name.clone(), km: a.km };
    let used: std::collections::HashSet<&str> = paired.values().map(|(id, _)| id.as_str()).collect();
    (0..7)
        .map(|i| {
            let date = (from + Duration::days(i)).to_string();
            let plans = plans
                .iter()
                .filter(|p| p.date == date)
                .map(|p| PlanItem {
                    id: p.id.clone(),
                    text: p.text.clone(),
                    status: p.status.clone(),
                    kind: calendar::plan_kind(&p.text),
                    activity: paired.get(&p.id).and_then(|(id, _)| by_id.get(id.as_str())).map(|a| r(a)),
                })
                .collect();
            let extra = acts.iter().filter(|a| a.date == date && !used.contains(a.id.as_str())).map(r).collect();
            Day { date, plans, extra }
        })
        .collect()
}

fn moving(df: &DataFrame, from: NaiveDate, to: NaiveDate) -> f64 {
    let (d, s) = (col_str(df, "date"), col_f64(df, "duration_s"));
    let (from, to) = (from.to_string(), to.to_string());
    d.iter().zip(s).filter(|(d, _)| **d >= from && **d <= to).filter_map(|(_, s)| s).sum()
}

pub fn build(rt: &Runtime, today: NaiveDate) -> Result<Overview> {
    let trust = rt.trust();
    let trust: Vec<&str> = trust.iter().map(String::as_str).collect();
    let acts = match rt.store.read(&ACTIVITIES)? {
        Some(df) => activities::dedupe(&df, &trust)?,
        None => DataFrame::empty(),
    };
    let has = acts.height() > 0;

    // týden plán proti skutečnosti
    let from = monday(today);
    let to = from + Duration::days(6);
    let (f, t) = (from.to_string(), to.to_string());
    let plans = calendar::load_plans(rt, &f, &t)?;
    let week_acts = calendar::load_acts(rt, &f, &t)?;
    let days = build_week(&plans, &week_acts, from);
    let real: Vec<&PlanItem> = days.iter().flat_map(|d| &d.plans).filter(|p| p.kind != "rest").collect();
    let week = Week {
        from: f.clone(),
        to: t.clone(),
        km: week_acts.iter().filter(|a| a.typ.contains("running")).filter_map(|a| a.km).sum(),
        moving_s: if has { moving(&acts, from, to) } else { 0.0 },
        prev_moving_s: if has { moving(&acts, from - Duration::days(7), today - Duration::days(7)) } else { 0.0 },
        planned: real.len(),
        done: real.iter().filter(|p| p.activity.is_some() || p.status == "done").count(),
        days,
    };

    let volume = if has { fill_weeks(&activities::volume(&acts, "week")?, today, VOLUME_WEEKS) } else { vec![] };

    let health = match rt.store.read(&HEALTH_DAILY)? {
        Some(df) => {
            let df = health::by_trust(&df, &trust)?;
            Health {
                hrv: metric(&series(&df, "hrv_avg"), today),
                rhr: metric(&series(&df, "rhr"), today),
                sleep_s: metric(&series(&df, "sleep_s"), today),
                body_battery: metric(&series(&df, "bb_max"), today),
            }
        }
        None => Health::default(),
    };

    let next_race = match calendar::races(rt)? {
        Some(df) => {
            let df = df.lazy().filter(col("date").gt_eq(lit(today.to_string()))).sort(["date"], Default::default()).collect()?;
            (df.height() > 0).then(|| {
                let date = col_str(&df, "date")[0].clone();
                let days = date.parse::<NaiveDate>().map(|d| (d - today).num_days()).unwrap_or(0);
                Race {
                    name: col_str(&df, "name")[0].clone(),
                    date,
                    days,
                    distance_m: col_f64(&df, "distance_m")[0],
                    goal_time_s: col_f64(&df, "goal_time_s")[0],
                }
            })
        }
        None => None,
    };

    let recent = if has { recent(rt, &acts, 6)? } else { vec![] };
    let (wf, wt) = (today + Duration::days(1), today + Duration::days(WATCH_DAYS));
    let watch = build_watch(&calendar::load_plans(rt, &wf.to_string(), &wt.to_string())?, &crate::calendar_api::load_workouts(rt, crate::easy_pace::estimate(rt, today).sec_per_km)?, wf, wt);

    Ok(Overview { today: today.to_string(), week, volume, health, next_race, recent, cards: rt.cards(), watch })
}

/// Souhrn tréninků do hodinek: běžecké položky plánu (naplánované nebo upravené) a stav jejich převodu a odeslání.
pub fn build_watch(plans: &[Plan], workouts: &HashMap<String, crate::calendar_api::WorkoutPreview>, from: NaiveDate, to: NaiveDate) -> Watch {
    let mut w = Watch { from: from.to_string(), to: to.to_string(), ..Default::default() };
    let mut plans: Vec<&Plan> =
        plans.iter().filter(|p| calendar::plan_kind(&p.text) == "running" && (p.status == "planned" || p.status == "modified")).collect();
    plans.sort_by(|a, b| a.date.cmp(&b.date));
    for p in plans {
        w.runs += 1;
        let Some(wo) = workouts.get(&p.id) else { continue };
        let issue = |kind, reason: Option<String>| WatchIssue { date: p.date.clone(), plan_id: p.id.clone(), text: p.text.clone(), kind, reason };
        if wo.status == "review" {
            w.issues.push(issue("review", wo.reason.clone()));
            continue;
        }
        match wo.push.as_ref().map(|s| s.state.as_str()) {
            Some("sent") => w.sent += 1,
            Some("pending") => w.pending += 1,
            Some("failed") => w.issues.push(issue("failed", wo.push.as_ref().and_then(|s| s.note.clone()))),
            _ => {}
        }
    }
    w
}

fn recent(rt: &Runtime, acts: &DataFrame, n: u32) -> Result<Vec<Activity>> {
    let df = acts.clone().lazy().sort(["start"], SortMultipleOptions::default().with_order_descending(true)).limit(n).collect()?;
    let c = |k| col_str(&df, k);
    let n = |k| col_f64(&df, k);
    let (id, name, start, date, typ) = (c("id"), c("name"), c("start"), c("date"), c("type"));
    let (dist, dur, spd, hr) = (n("distance_m"), n("duration_s"), n("avg_speed"), n("avg_hr"));
    // položky plánu ve dnech těchto aktivit, napárované stejně jako v kalendáři
    let (lo, hi) = (date.iter().min().cloned().unwrap_or_default(), date.iter().max().cloned().unwrap_or_default());
    let plans = calendar::load_plans(rt, &lo, &hi)?;
    let day_acts = calendar::load_acts(rt, &lo, &hi)?;
    let paired = calendar::pair(&plans, &day_acts);
    let plan_of: HashMap<&str, &str> =
        paired.iter().filter_map(|(pid, (aid, _))| plans.iter().find(|p| &p.id == pid).map(|p| (aid.as_str(), p.text.as_str()))).collect();
    Ok((0..df.height())
        .map(|i| Activity {
            id: id[i].clone(),
            name: name[i].clone(),
            start: start[i].clone(),
            date: date[i].clone(),
            typ: typ[i].clone(),
            distance_m: dist[i],
            duration_s: dur[i],
            avg_speed: spd[i],
            avg_hr: hr[i],
            plan: plan_of.get(id[i].as_str()).map(|s| s.to_string()),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn tydny_vcetne_prazdnych() {
        let vol = df!("week" => ["2026-W10", "2026-W12"], "km" => [20.0, 30.0], "hours" => [2.0, 3.0], "runs" => [3.0, 4.0]).unwrap();
        // 2026-03-18 je středa 12. týdne
        let w = fill_weeks(&vol, d("2026-03-18"), 3);
        assert_eq!(w.iter().map(|w| w.week.as_str()).collect::<Vec<_>>(), ["2026-W10", "2026-W11", "2026-W12"]);
        assert_eq!(w.iter().map(|w| w.km).collect::<Vec<_>>(), [20.0, 0.0, 30.0]);
        assert_eq!(w[0].start, "2026-03-02");
        assert_eq!(w[2].runs, 4);
    }

    #[test]
    fn metrika_posledni_a_prumery() {
        let s: BTreeMap<NaiveDate, f64> =
            (0..28).map(|i| (d("2026-03-01") + Duration::days(i), if i >= 21 { 60.0 } else { 50.0 })).collect();
        let m = metric(&s, d("2026-03-28"));
        assert_eq!(m.last, Some(60.0));
        assert_eq!(m.last_date.as_deref(), Some("2026-03-28"));
        assert_eq!(m.avg7, Some(60.0));
        assert!((m.avg28.unwrap() - 52.5).abs() < 1e-9);
        assert_eq!(metric(&BTreeMap::new(), d("2026-03-28")), Metric::default());
    }

    #[test]
    fn hodinky_ke_kontrole() {
        use crate::calendar_api::{PushState, WorkoutPreview};
        let plan = |id: &str, date: &str, text: &str, status: &str| Plan {
            id: id.into(),
            date: date.into(),
            text: text.into(),
            status: status.into(),
            ..Default::default()
        };
        let wo = |status: &str, reason: Option<&str>, push: Option<(&str, Option<&str>)>| WorkoutPreview {
            name: "x".into(),
            status: status.into(),
            reason: reason.map(Into::into),
            lines: vec![],
            km: None,
            min: None,
            push: push.map(|(s, n)| PushState { state: s.into(), note: n.map(Into::into), at: None }),
        };
        let plans = [
            plan("p4", "2026-03-05", "Závod 10 km", "planned"),
            plan("p1", "2026-03-02", "Volný běh 10km", "planned"),
            plan("p2", "2026-03-03", "Intervaly 6x1km", "modified"),
            plan("p3", "2026-03-04", "Volný běh 8km", "planned"),
            plan("p5", "2026-03-06", "Volno", "planned"),
            plan("p6", "2026-03-07", "Volný běh 5km", "skipped"),
            plan("p7", "2026-03-08", "Klus 6km", "planned"),
        ];
        let workouts: HashMap<String, WorkoutPreview> = [
            ("p1", wo("ok", None, Some(("sent", None)))),
            ("p2", wo("ok", None, Some(("pending", Some("nasucho: vytvořit"))))),
            ("p3", wo("ok", None, Some(("failed", Some("garmin POST /workouts: 500"))))),
            ("p4", wo("review", Some("závod"), None)),
            ("p6", wo("ok", None, Some(("sent", None)))),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let w = build_watch(&plans, &workouts, d("2026-03-02"), d("2026-03-14"));
        assert_eq!((w.runs, w.sent, w.pending), (5, 1, 1), "volno a vynechaný se nepočítají, p7 bez převodu ano");
        assert_eq!(w.issues.iter().map(|i| (i.plan_id.as_str(), i.kind)).collect::<Vec<_>>(), [("p3", "failed"), ("p4", "review")]);
        assert_eq!(w.issues[1].reason.as_deref(), Some("závod"));
    }

    #[test]
    fn tyden_s_parovanim() {
        let plan = |id: &str, date: &str, text: &str| Plan {
            id: id.into(),
            date: date.into(),
            text: text.into(),
            status: "planned".into(),
            ..Default::default()
        };
        let act =
            |id: &str, date: &str, typ: &str| Act { id: id.into(), date: date.into(), name: id.into(), typ: typ.into(), km: Some(10.0) };
        let plans = [plan("p1", "2026-03-02", "10 km klus"), plan("p2", "2026-03-04", "Volno")];
        let acts = [act("a1", "2026-03-02", "running"), act("a2", "2026-03-03", "cycling")];
        let days = build_week(&plans, &acts, d("2026-03-02"));
        assert_eq!(days.len(), 7);
        assert_eq!(days[0].plans[0].activity.as_ref().map(|a| a.id.as_str()), Some("a1"));
        assert!(days[0].extra.is_empty());
        assert_eq!(days[1].extra[0].id, "a2");
        assert_eq!(days[2].plans[0].kind, "rest");
        assert_eq!(days[6].date, "2026-03-08");
    }
}
