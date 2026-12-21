//! Stahování dat z Garmin mostu (služba services/garmin-bridge) a převod do tabulek.
use anyhow::{Context, Result};
use chrono::{Datelike, Duration, NaiveDate};
use polars::prelude::*;
use runlab_core::schema::{record_id, DEFAULT_ATHLETE};
use serde_json::Value;

/// Zdroj, pod kterým se data z mostu ukládají (budoucí modul garmin-bridge, #10).
pub const SOURCE: &str = "garmin-bridge";

/// Klient Garmin mostu. Most odpovídá `{"data": …}`, při chybě `{"error": "…"}`.
pub struct Garmin {
    pub base: String,
    pub key: String,
    pub http: reqwest::Client,
}

impl Garmin {
    pub async fn get(&self, path: &str) -> Result<Value> {
        let r = self
            .http
            .get(format!("{}{}", self.base, path))
            .bearer_auth(&self.key)
            .send()
            .await?;
        let status = r.status();
        let mut body: Value = r.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let err = body.get("error").and_then(Value::as_str).unwrap_or("bez popisu");
            anyhow::bail!("garmin {path}: {status} {err}");
        }
        Ok(body.get_mut("data").map(Value::take).unwrap_or(Value::Null))
    }
}

fn f(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(Value::as_f64)
}

fn iso_week(d: NaiveDate) -> String {
    let w = d.iso_week();
    format!("{}-W{:02}", w.year(), w.week())
}

/// Garmin vrací aktivity jako pole objektů; převádíme je na kanonickou tabulku `activities`.
pub fn activities_df(items: &[Value]) -> Result<DataFrame> {
    let (mut id, mut ext) = (vec![], vec![]);
    let (mut start, mut date, mut week, mut month) = (vec![], vec![], vec![], vec![]);
    let (mut name, mut typ) = (vec![], vec![]);
    let (mut dist, mut dur, mut hr, mut maxhr, mut elev, mut kcal, mut speed, mut te) =
        (vec![], vec![], vec![], vec![], vec![], vec![], vec![], vec![]);

    for a in items {
        let Some(aid) = a.get("activityId").and_then(Value::as_i64) else { continue };
        let s = a.get("startTimeLocal").and_then(Value::as_str).unwrap_or("");
        let Ok(d) = NaiveDate::parse_from_str(s.get(..10).unwrap_or(""), "%Y-%m-%d") else { continue };
        ext.push(aid.to_string());
        id.push(record_id(SOURCE, &aid.to_string()));
        start.push(s.to_string());
        date.push(d.to_string());
        week.push(iso_week(d));
        month.push(format!("{}-{:02}", d.year(), d.month()));
        name.push(a.get("activityName").and_then(Value::as_str).unwrap_or("").to_string());
        typ.push(
            a.pointer("/activityType/typeKey").and_then(Value::as_str).unwrap_or("other").to_string(),
        );
        dist.push(f(a, "distance"));
        dur.push(f(a, "duration"));
        hr.push(f(a, "averageHR"));
        maxhr.push(f(a, "maxHR"));
        elev.push(f(a, "elevationGain"));
        kcal.push(f(a, "calories"));
        speed.push(f(a, "averageSpeed"));
        te.push(f(a, "aerobicTrainingEffect"));
    }

    let n = id.len();
    Ok(df!(
        "id" => id, "athlete_id" => vec![DEFAULT_ATHLETE; n], "source" => vec![SOURCE; n],
        "external_id" => ext, "start" => start, "date" => date, "week" => week, "month" => month,
        "name" => name, "type" => typ, "distance_m" => dist, "duration_s" => dur,
        "avg_hr" => hr, "max_hr" => maxhr, "elevation_m" => elev, "kcal" => kcal,
        "avg_speed" => speed, "aerobic_te" => te
    )?)
}

/// Aktivity po 60denních oknech, ať odpověď Garminu zůstane malá.
pub async fn fetch_activities(sc: &Garmin, from: NaiveDate, to: NaiveDate) -> Result<DataFrame> {
    let mut all: Vec<Value> = vec![];
    let mut cur = from;
    while cur <= to {
        let end = (cur + Duration::days(59)).min(to);
        let v = sc.get(&format!("/activities/by-date?start={cur}&end={end}")).await?;
        all.extend(v.as_array().cloned().unwrap_or_default());
        cur = end + Duration::days(1);
    }
    activities_df(&all)
}

/// Denní zdravotní metriky. Tvary JSON odpovědí Garminu nejsou garantované,
/// proto vše čteme defenzivně a chybějící hodnoty zůstanou null.
pub async fn fetch_wellness_day(sc: &Garmin, day: NaiveDate) -> Result<DataFrame> {
    let d = day.to_string();
    let hrv = sc.get(&format!("/wellness/hrv?day={d}")).await.unwrap_or(Value::Null);
    let rhr = sc.get(&format!("/wellness/rhr?day={d}")).await.unwrap_or(Value::Null);
    let sleep = sc.get(&format!("/wellness/sleep?day={d}")).await.unwrap_or(Value::Null);
    let ready = sc.get(&format!("/wellness/readiness?day={d}")).await.unwrap_or(Value::Null);
    let bb = sc.get(&format!("/wellness/body-battery?start={d}&end={d}")).await.unwrap_or(Value::Null);

    let hrv_avg = hrv.pointer("/hrvSummary/lastNightAvg").and_then(Value::as_f64);
    let rhr_v = rhr
        .pointer("/allMetrics/metricsMap/WELLNESS_RESTING_HEART_RATE/0/value")
        .and_then(Value::as_f64);
    let sleep_s = sleep.pointer("/dailySleepDTO/sleepTimeSeconds").and_then(Value::as_f64);
    let sleep_score = sleep.pointer("/dailySleepDTO/sleepScores/overall/value").and_then(Value::as_f64);
    let ready_score = ready.get(0).and_then(|r| r.get("score")).and_then(Value::as_f64);
    let vals: Vec<f64> = bb
        .get(0)
        .and_then(|x| x.get("bodyBatteryValuesArray"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|p| p.get(1).and_then(Value::as_f64)).collect())
        .unwrap_or_default();
    let bb_max = vals.iter().cloned().fold(None, |m: Option<f64>, v| Some(m.map_or(v, |x| x.max(v))));
    let bb_min = vals.iter().cloned().fold(None, |m: Option<f64>, v| Some(m.map_or(v, |x| x.min(v))));

    df!(
        "athlete_id" => vec![DEFAULT_ATHLETE], "source" => vec![SOURCE],
        "date" => vec![d], "hrv_avg" => vec![hrv_avg], "rhr" => vec![rhr_v],
        "sleep_s" => vec![sleep_s], "sleep_score" => vec![sleep_score],
        "readiness" => vec![ready_score], "bb_max" => vec![bb_max], "bb_min" => vec![bb_min]
    )
    .context("wellness df")
}
