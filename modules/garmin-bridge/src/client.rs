//! Klient Garmin mostu (služba services/garmin-bridge) a převod odpovědí do kanonických tabulek.
use anyhow::{Context, Result};
use chrono::{Datelike, Duration, NaiveDate};
use polars::prelude::*;
use runlab_core::schema::{record_id, DEFAULT_ATHLETE};
use serde_json::Value;

/// Zdroj, pod kterým se data z mostu ukládají (= id modulu).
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

    /// Zápis přes most (`POST`/`PUT` s JSON tělem), jen endpointy pro tréninky (#106).
    pub async fn send(&self, method: reqwest::Method, path: &str, body: &Value) -> Result<Value> {
        let r = self.http.request(method.clone(), format!("{}{}", self.base, path)).bearer_auth(&self.key).json(body).send().await?;
        let status = r.status();
        let mut body: Value = r.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let err = body.get("error").and_then(Value::as_str).unwrap_or("bez popisu");
            anyhow::bail!("garmin {method} {path}: {status} {err}");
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
    let mut vo2 = vec![];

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
        vo2.push(f(a, "vO2MaxValue"));
    }

    let n = id.len();
    Ok(df!(
        "id" => id, "athlete_id" => vec![DEFAULT_ATHLETE; n], "source" => vec![SOURCE; n],
        "external_id" => ext, "start" => start, "date" => date, "week" => week, "month" => month,
        "name" => name, "type" => typ, "distance_m" => dist, "duration_s" => dur,
        "avg_hr" => hr, "max_hr" => maxhr, "elevation_m" => elev, "kcal" => kcal,
        "avg_speed" => speed, "aerobic_te" => te, "vo2max" => vo2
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
    let ready_score = readiness_score(&ready);
    let (bb_min, bb_max) = body_battery_range(&bb);

    df!(
        "athlete_id" => vec![DEFAULT_ATHLETE], "source" => vec![SOURCE],
        "date" => vec![d], "hrv_avg" => vec![hrv_avg], "rhr" => vec![rhr_v],
        "sleep_s" => vec![sleep_s], "sleep_score" => vec![sleep_score],
        "readiness" => vec![ready_score], "bb_max" => vec![bb_max], "bb_min" => vec![bb_min]
    )
    .context("wellness df")
}

/// Skóre připravenosti z `/wellness/readiness`. Garmin vrací seznam záznamů za den
/// (ranní po probuzení a pozdější aktualizace): bereme ranní (`AFTER_WAKEUP_RESET`),
/// jinak nejnovější podle `timestamp`. Ranní skóre ukazuje i Garmin v ranním přehledu.
pub fn readiness_score(v: &Value) -> Option<f64> {
    let score = |e: &Value| e.get("score").and_then(Value::as_f64);
    let entries: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        Value::Object(_) => vec![v],
        _ => vec![],
    };
    let entries: Vec<&Value> = entries.into_iter().filter(|e| score(e).is_some()).collect();
    let morning = entries
        .iter()
        .find(|e| e.get("inputContext").and_then(Value::as_str) == Some("AFTER_WAKEUP_RESET"));
    let ts = |e: &&&Value| e.get("timestamp").and_then(Value::as_str).unwrap_or("").to_string();
    morning.or_else(|| entries.iter().max_by_key(ts)).and_then(|e| score(e))
}

/// Minimum a maximum Body Battery za den z `/wellness/body-battery`. Sloupec úrovně
/// hledáme podle `bodyBatteryValueDescriptorDTOList` (klíč `bodyBatteryLevel`),
/// bez popisu sloupců platí `[čas, úroveň]`.
pub fn body_battery_range(v: &Value) -> (Option<f64>, Option<f64>) {
    let Some(day) = v.get(0) else { return (None, None) };
    let idx = day
        .get("bodyBatteryValueDescriptorDTOList")
        .and_then(Value::as_array)
        .and_then(|a| {
            a.iter().find(|d| d.get("bodyBatteryValueDescriptorKey").and_then(Value::as_str) == Some("bodyBatteryLevel"))
        })
        .and_then(|d| d.get("bodyBatteryValueDescriptorIndex").and_then(Value::as_u64))
        .unwrap_or(1) as usize;
    let vals: Vec<f64> = day
        .get("bodyBatteryValuesArray")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|p| p.get(idx).and_then(Value::as_f64)).collect())
        .unwrap_or_default();
    let min = vals.iter().copied().reduce(f64::min);
    let max = vals.iter().copied().reduce(f64::max);
    (min, max)
}

/// Kola aktivity z odpovědi `/activities/{id}/splits` (`lapDTOs`).
pub fn laps_df(activity_id: &str, v: &Value) -> Result<DataFrame> {
    let laps = v.get("lapDTOs").and_then(Value::as_array).cloned().unwrap_or_default();
    let (mut lap, mut off, mut dist, mut dur, mut hr, mut mx, mut spd, mut el) =
        (vec![], vec![], vec![], vec![], vec![], vec![], vec![], vec![]);
    let (mut kind, mut cad): (Vec<Option<String>>, Vec<Option<f64>>) = (vec![], vec![]);
    let mut acc = 0.0;
    for (i, l) in laps.iter().enumerate() {
        let d = f(l, "duration");
        lap.push(l.get("lapIndex").and_then(Value::as_i64).unwrap_or(i as i64 + 1));
        off.push(Some(acc));
        acc += d.unwrap_or(0.0);
        dist.push(f(l, "distance"));
        dur.push(d);
        hr.push(f(l, "averageHR"));
        mx.push(f(l, "maxHR"));
        spd.push(f(l, "averageSpeed"));
        el.push(f(l, "elevationGain"));
        kind.push(l.get("intensityType").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_uppercase));
        cad.push(f(l, "averageRunCadence"));
    }
    let n = lap.len();
    Ok(df!(
        "athlete_id" => vec![DEFAULT_ATHLETE; n], "activity_id" => vec![activity_id; n], "lap" => lap,
        "start_offset_s" => off, "distance_m" => dist, "duration_s" => dur, "avg_hr" => hr, "max_hr" => mx,
        "avg_speed" => spd, "elevation_m" => el, "intensity" => kind, "avg_cadence" => cad
    )?)
}

/// Časová řada z odpovědi `/activities/{id}/details`: `metricDescriptors` říká, na kterém indexu
/// v `activityDetailMetrics[].metrics` je která veličina. Neznámé nebo chybějící = null.
pub fn stream_df(activity_id: &str, v: &Value) -> Result<DataFrame> {
    let desc = v.get("metricDescriptors").and_then(Value::as_array).cloned().unwrap_or_default();
    let idx = |keys: &[&str]| {
        keys.iter().find_map(|k| {
            desc.iter()
                .find(|d| d.get("key").and_then(Value::as_str) == Some(k))
                .and_then(|d| d.get("metricsIndex").and_then(Value::as_u64))
                .map(|i| i as usize)
        })
    };
    let (i_dur, i_ts, i_hr, i_spd, i_ele, i_cad, i_dist, i_lat, i_lon) = (
        idx(&["sumDuration", "sumElapsedDuration"]),
        idx(&["directTimestamp"]),
        idx(&["directHeartRate"]),
        idx(&["directSpeed"]),
        idx(&["directElevation"]),
        idx(&["directRunCadence", "directDoubleCadence", "directBikeCadence"]),
        idx(&["sumDistance"]),
        idx(&["directLatitude"]),
        idx(&["directLongitude"]),
    );
    let rows = v.get("activityDetailMetrics").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut cols: [Vec<Option<f64>>; 8] = Default::default();
    let mut t = vec![];
    let mut first_ts = None;
    for r in &rows {
        let Some(m) = r.get("metrics").and_then(Value::as_array) else { continue };
        let at = |i: Option<usize>| i.and_then(|i| m.get(i)).and_then(Value::as_f64);
        let secs = at(i_dur).or_else(|| {
            let ts = at(i_ts)?;
            let f0 = *first_ts.get_or_insert(ts);
            Some((ts - f0) / 1000.0)
        });
        let Some(secs) = secs else { continue };
        t.push(secs);
        for (c, i) in cols.iter_mut().zip([i_hr, i_spd, i_ele, i_cad, i_dist, i_lat, i_lon, None]) {
            c.push(at(i));
        }
    }
    let n = t.len();
    let [hr, spd, ele, cad, dist, lat, lon, _] = cols;
    let df = df!(
        "athlete_id" => vec![DEFAULT_ATHLETE; n], "activity_id" => vec![activity_id; n], "t" => t,
        "hr" => hr, "speed" => spd, "elevation" => ele, "cadence" => cad, "distance_m" => dist, "lat" => lat, "lon" => lon
    )?;
    // stejný čas dvakrát (Garmin občas) = klíč by kolidoval
    Ok(df.unique_stable(Some(&["t".to_string()]), UniqueKeepStrategy::First, None)?)
}

/// Klíče predikcí v profilu a odpovídající pole odpovědi Garminu (sekundy).
pub const PREDICTIONS: &[(&str, &str)] =
    &[("pred_5k", "time5K"), ("pred_10k", "time10K"), ("pred_half", "timeHalfMarathon"), ("pred_marathon", "timeMarathon")];

/// Predikce závodních časů z `/race-predictions`: den a hodnoty v sekundách podle klíčů profilu.
/// Garmin vrací objekt, s rozsahem dat pole; bere se nejnovější den. `None`, když nic nedává smysl.
pub fn predictions(v: &Value, today: NaiveDate) -> Option<(String, Vec<(&'static str, f64)>)> {
    let latest = match v {
        Value::Array(items) => items.iter().max_by_key(|i| i.get("calendarDate").and_then(Value::as_str).unwrap_or("").to_string())?,
        Value::Object(_) => v,
        _ => return None,
    };
    let day = latest
        .get("calendarDate")
        .and_then(Value::as_str)
        .and_then(|s| NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok())
        .unwrap_or(today);
    // nesmyslné hodnoty (0, záporné, nad 24 h) se zahodí
    let vals: Vec<(&'static str, f64)> =
        PREDICTIONS.iter().filter_map(|(k, g)| Some((*k, f(latest, g).filter(|s| *s > 0.0 && *s < 86_400.0)?))).collect();
    (!vals.is_empty()).then(|| (day.to_string(), vals))
}

/// Nastavení tepových zón z `/hr-zones` (seznam profilů podle sportu): přednostně běh, jinak výchozí.
/// Vrací spodní hranice Z1–Z5, max. tep a popis (sport, metoda). `None`, když hranice nedávají smysl.
pub fn hr_zones(v: &Value) -> Option<([f64; 5], Option<f64>, String)> {
    let items = v.as_array()?;
    let pick = |sport: &str| items.iter().find(|i| i.get("sport").and_then(Value::as_str).is_some_and(|s| s.eq_ignore_ascii_case(sport)));
    let z = pick("RUNNING").or_else(|| pick("DEFAULT")).or(items.first())?;
    let mut from = [0.0; 5];
    for (i, b) in from.iter_mut().enumerate() {
        *b = f(z, &format!("zone{}Floor", i + 1))?;
    }
    if !from.iter().all(|b| (30.0..=250.0).contains(b)) || !from.windows(2).all(|w| w[0] < w[1]) {
        return None;
    }
    let max = f(z, "maxHeartRateUsed").filter(|m| *m > from[4] && *m <= 250.0);
    let sport = z.get("sport").and_then(Value::as_str).unwrap_or("?");
    let method = z.get("trainingMethod").and_then(Value::as_str).unwrap_or("?");
    Some((from, max, format!("Garmin {sport}, {method}")))
}

/// Cíl v `workout_status` pro kalendář Garminu.
pub const WATCH_TARGET: &str = "garmin";

/// Trénink naplánovaný v kalendáři Garminu.
#[derive(Debug, PartialEq)]
pub struct Scheduled {
    pub schedule_id: String,
    pub workout_id: Option<String>,
    pub date: String,
    pub name: Option<String>,
    pub sport: Option<String>,
}

/// První nalezená hodnota (text nebo číslo) z několika možných cest.
fn first(v: &Value, paths: &[&str]) -> Option<String> {
    paths.iter().find_map(|p| match v.pointer(p)? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

/// Odpověď `/calendar` (garminconnect `get_scheduled_workouts_by_period`). Tvar není garantovaný:
/// bere seznam, nebo první seznam uvnitř objektu; položky bez data nebo id přeskočí.
pub fn scheduled(v: &Value) -> Vec<Scheduled> {
    let items: &[Value] = match v {
        Value::Array(a) => a,
        Value::Object(o) => o.values().find_map(Value::as_array).map(Vec::as_slice).unwrap_or(&[]),
        _ => &[],
    };
    items
        .iter()
        .filter(|it| it.get("itemType").and_then(Value::as_str).is_none_or(|t| t == "workout"))
        .filter_map(|it| {
            let date = first(it, &["/date", "/calendarDate", "/scheduledDate"])?;
            let date = date.get(..10).filter(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok())?.to_string();
            Some(Scheduled {
                schedule_id: first(it, &["/workoutScheduleId", "/scheduleId", "/id"])?,
                workout_id: first(it, &["/workoutId", "/workout/workoutId"]),
                date,
                name: first(it, &["/workoutName", "/title", "/workout/workoutName"]),
                sport: first(it, &["/sportTypeKey", "/sportType/sportTypeKey", "/workout/sportType/sportTypeKey"]),
            })
        })
        .collect()
}

/// Řádky `workout_status` pro tréninky v kalendáři Garminu (`state` = `scheduled`).
pub fn scheduled_df(items: &[Scheduled]) -> Result<DataFrame> {
    let s = |f: &dyn Fn(&Scheduled) -> Option<String>| items.iter().map(f).collect::<Vec<_>>();
    Ok(df!(
        "athlete_id" => vec![DEFAULT_ATHLETE; items.len()],
        "workout_id" => s(&|x| Some(format!("garmin-cal:{}", x.schedule_id))),
        "target" => vec![WATCH_TARGET; items.len()],
        "external_id" => s(&|x| x.workout_id.clone()),
        "date" => s(&|x| Some(x.date.clone())),
        "state" => vec!["scheduled"; items.len()],
        "name" => s(&|x| x.name.clone()),
        "sport" => s(&|x| x.sport.clone()),
    )?)
}

/// Závod z kalendáře Garminu (`/events`).
#[derive(Debug, Clone, PartialEq)]
pub struct RaceEvent {
    pub id: String,
    pub date: String,
    pub name: String,
    pub distance_m: Option<f64>,
    pub goal_time_s: Option<f64>,
    pub primary: bool,
    pub location: Option<String>,
}

/// Závody z odpovědi `/events`: jen položky, které nejsou výslovně jen cílem (`race: false`).
pub fn race_events(v: &Value) -> Vec<RaceEvent> {
    let items: &[Value] = match v {
        Value::Array(a) => a,
        Value::Object(o) => o.values().find_map(Value::as_array).map(Vec::as_slice).unwrap_or(&[]),
        _ => &[],
    };
    let num = |v: Option<&Value>| v.and_then(|x| x.as_f64().or_else(|| x.as_str()?.trim().parse().ok()));
    let text = |it: &Value, p: &[&str]| p.iter().find_map(|p| it.pointer(p)?.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    items
        .iter()
        .filter(|it| it.get("race").or_else(|| it.get("isRace")).and_then(Value::as_bool) != Some(false))
        .filter_map(|it| {
            let id = match it.get("id").or_else(|| it.get("eventId"))? {
                Value::Number(n) => n.to_string(),
                Value::String(s) if !s.is_empty() => s.clone(),
                _ => return None,
            };
            let date = text(it, &["/date", "/eventDate", "/calendarDate"])?.get(..10)?.to_string();
            chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d").ok()?;
            let target = it.get("completionTarget");
            let distance_m = target
                .filter(|t| t.get("unitType").and_then(Value::as_str).is_none_or(|u| u == "distance"))
                .and_then(|t| {
                    let v = num(t.get("value"))?;
                    let f = match t.get("unit").and_then(Value::as_str).unwrap_or("meter") {
                        "kilometer" | "km" => 1000.0,
                        "mile" | "mi" => 1609.344,
                        "meter" | "m" => 1.0,
                        _ => return None,
                    };
                    Some(v * f)
                })
                .filter(|m| *m > 0.0);
            let goal = it.pointer("/eventCustomization/customGoal");
            let goal_time_s = goal
                .filter(|g| g.get("unitType").and_then(Value::as_str).is_none_or(|u| u == "time"))
                .and_then(|g| num(g.get("value")))
                .filter(|s| *s > 0.0);
            let primary = ["/eventCustomization/isPrimaryEvent", "/isPrimaryEvent", "/primaryEvent"]
                .iter()
                .any(|p| it.pointer(p).and_then(Value::as_bool) == Some(true));
            Some(RaceEvent {
                id,
                date,
                name: text(it, &["/eventName", "/title", "/name"]).unwrap_or_else(|| "Závod".into()),
                distance_m,
                goal_time_s,
                primary,
                location: text(it, &["/location", "/locationName"]),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Syntetické vzorky ve tvaru skutečných odpovědí mostu (#28), hodnoty jsou vymyšlené.

    #[test]
    fn pripravenost_bere_ranni_zaznam() {
        let v = json!([
            {"timestamp": "2026-01-05T15:00:00.0", "score": 40, "level": "LOW", "inputContext": "UPDATE_REALTIME_VARIABLES"},
            {"timestamp": "2026-01-05T05:30:00.0", "score": 72, "level": "HIGH", "inputContext": "AFTER_WAKEUP_RESET"},
        ]);
        assert_eq!(readiness_score(&v), Some(72.0));
    }

    #[test]
    fn pripravenost_bez_ranniho_bere_nejnovejsi() {
        let v = json!([
            {"timestamp": "2026-01-05T05:30:00.0", "score": 60, "inputContext": null},
            {"timestamp": "2026-01-05T15:00:00.0", "score": 45, "inputContext": null},
            {"timestamp": "2026-01-05T18:00:00.0", "score": null},
        ]);
        assert_eq!(readiness_score(&v), Some(45.0));
        assert_eq!(readiness_score(&json!([])), None);
        assert_eq!(readiness_score(&Value::Null), None);
        assert_eq!(readiness_score(&json!({"score": 55})), Some(55.0));
    }

    #[test]
    fn body_battery_podle_popisu_sloupcu() {
        let v = json!([{
            "date": "2026-01-05", "charged": 50, "drained": 60,
            "bodyBatteryValuesArray": [[1767571200000i64, 35], [1767600000000i64, 81], [1767650000000i64, 22]],
            "bodyBatteryValueDescriptorDTOList": [
                {"bodyBatteryValueDescriptorIndex": 0, "bodyBatteryValueDescriptorKey": "timestamp"},
                {"bodyBatteryValueDescriptorIndex": 1, "bodyBatteryValueDescriptorKey": "bodyBatteryLevel"}
            ]
        }]);
        assert_eq!(body_battery_range(&v), (Some(22.0), Some(81.0)));
        // Jiné pořadí sloupců: úroveň se najde podle popisu, null hodnoty se vynechají.
        let v = json!([{
            "bodyBatteryValuesArray": [["MEASURED", 30, 1], ["MEASURED", null, 2], ["MEASURED", 70, 3]],
            "bodyBatteryValueDescriptorDTOList": [
                {"bodyBatteryValueDescriptorIndex": 1, "bodyBatteryValueDescriptorKey": "bodyBatteryLevel"},
                {"bodyBatteryValueDescriptorIndex": 2, "bodyBatteryValueDescriptorKey": "timestamp"}
            ]
        }]);
        assert_eq!(body_battery_range(&v), (Some(30.0), Some(70.0)));
        assert_eq!(body_battery_range(&json!([{"bodyBatteryValuesArray": [[1, 20], [2, 80]]}])), (Some(20.0), Some(80.0)));
        assert_eq!(body_battery_range(&Value::Null), (None, None));
    }
}
