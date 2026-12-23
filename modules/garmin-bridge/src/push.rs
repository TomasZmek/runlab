//! Odeslání tréninků z runlabu do kalendáře Garminu a do hodinek (#106).
//!
//! Bere převedené tréninky (`workouts`, modul `plan-parser`) k běžeckým položkám plánu od zítřka
//! na 13 dní, převede je na JSON tréninku Garminu (cíle tempa, cíle tepu podle zón z runlabu)
//! a porovná s kalendářem Garminu. Každý odeslaný trénink nese v popisu značku
//! `#r <id plánu>.<otisk>.<datum>` (stejný tvar jako dosavadní workflow v n8n): podle ní se pozná,
//! co je beze změny, co přepsat a co přesunout. Trénink, který tam dřív poslalo n8n, se převezme
//! (stejný den a buď jeho značka, nebo popis = text plánu), takže nevznikne duplicita. Nic se nemaže.
//! Režim `nasucho` jen spočítá akce, `zapisovat` je provede.
use anyhow::{bail, Result};
use runlab_core::{
    watch_api::Zone,
    workout::{Approx, End, Kind, Step, Workout},
};
use serde_json::{json, Value};

/// Pomalá hranice tempa s plus (6:45+): hodinky hlídají jen příliš rychlý běh.
const OPEN_SLOW_LIMIT: u32 = 600;
/// Přibližné tempo bez plus (cca 7:00): nanejvýš o tolik sekund pomaleji.
const ABOUT_SLOWER: u32 = 15;
/// Popis tréninku v Garminu: text plánu (zkrácený) a značka.
const DESC_MAX: usize = 440;

/// Otisk jako v n8n (djb2 s xor), hex.
pub fn hash(t: &str) -> String {
    let mut h: u32 = 5381;
    // `for (const ch of t) … ch.charCodeAt(0)`: po znacích, z každého první jednotka UTF-16
    for ch in t.chars() {
        let mut buf = [0u16; 2];
        h = h.wrapping_mul(33) ^ ch.encode_utf16(&mut buf)[0] as u32;
    }
    format!("{h:x}")
}

fn fmt_pace(s: u32) -> String {
    format!("{}:{:02}", s / 60, s % 60)
}

/// Cíl tepu a zbytek poznámky z `TF do 150`, `do TF 150`, `Z2`.
fn hr_from_note(note: &str, zones: &[Zone]) -> Result<(Option<Value>, String, Option<String>)> {
    let lower = note.to_lowercase();
    let num_after = |pat: &str| -> Option<u32> {
        let i = lower.find(pat)? + pat.len();
        let digits: String = lower[i..].trim_start().chars().take_while(|c| c.is_ascii_digit()).collect();
        (2..=3).contains(&digits.len()).then(|| digits.parse().ok()).flatten()
    };
    let limit = num_after("tf do").or_else(|| num_after("do tf"));
    let named = note
        .split(|c: char| !c.is_alphanumeric())
        .find_map(|w| w.strip_prefix('Z').and_then(|n| n.parse::<usize>().ok()).filter(|n| (1..=5).contains(n)));
    let (target, label) = if let Some(bpm) = limit {
        let Some(z) = zones.iter().find(|z| (bpm as f64) >= z.low && (bpm as f64) <= z.high) else {
            bail!("limit tepu {bpm} je mimo zóny");
        };
        if (bpm as f64 - z.high).abs() < 0.5 {
            (Some(json!({"zone": z.n})), format!("Z{}", z.n))
        } else {
            (Some(json!({"low": z.low, "high": bpm})), format!("{}-{bpm} tepů", z.low))
        }
    } else if let Some(n) = named {
        (Some(json!({"zone": n})), format!("Z{n}"))
    } else {
        (None, String::new())
    };
    // zbytek poznámky bez cíle tepu a temp
    let mut rest = note.to_string();
    if target.is_some() {
        for pat in ["TF do", "tf do", "do TF", "do tf"] {
            while let Some(i) = rest.find(pat) {
                let end = rest[i + pat.len()..].trim_start();
                let skip = rest.len() - end.len() + end.chars().take_while(|c| c.is_ascii_digit()).count();
                rest.replace_range(i..skip, " ");
            }
        }
        rest = rest.split(' ').filter(|w| !(w.len() == 2 && w.starts_with('Z') && w[1..].parse::<u8>().is_ok_and(|n| (1..=5).contains(&n)))).collect::<Vec<_>>().join(" ");
    }
    let rest = rest
        .split([',', ';', '(', ')'])
        .map(|x| x.trim_matches(|c: char| c.is_whitespace() || c == '-' || c == '–' || c == '.'))
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    Ok((target, rest, (!label.is_empty()).then_some(label)))
}

struct Builder<'a> {
    zones: &'a [Zone],
    order: u32,
    group: u32,
    total: f64,
}

fn step_type(k: Kind) -> (u32, &'static str) {
    match k {
        Kind::Warmup => (1, "warmup"),
        Kind::Cooldown => (2, "cooldown"),
        Kind::Interval => (3, "interval"),
        Kind::Recovery => (4, "recovery"),
        Kind::Rest => (5, "rest"),
        Kind::Other | Kind::Repeat => (7, "other"),
    }
}

impl Builder<'_> {
    fn exec(&mut self, s: &Step, child: Option<u32>, mult: f64) -> Result<Value> {
        let (tid, tkey) = step_type(s.kind);
        let (eid, ekey) = match s.end {
            End::Lap => (1, "lap.button"),
            End::Time => (2, "time"),
            End::Distance => (3, "distance"),
            End::Iterations => bail!("opakování uvnitř opakování"),
        };
        self.order += 1;
        let (hr, note, _) = hr_from_note(s.note.as_deref().unwrap_or(""), self.zones)?;
        let mut v = json!({
            "type": "ExecutableStepDTO", "stepOrder": self.order,
            "stepType": {"stepTypeId": tid, "stepTypeKey": tkey, "displayOrder": tid},
            "childStepId": child,
            "description": (!note.is_empty()).then(|| note.chars().take(100).collect::<String>()),
            "endCondition": {"conditionTypeId": eid, "conditionTypeKey": ekey, "displayOrder": eid, "displayable": true},
            "endConditionValue": 1000, "preferredEndConditionUnit": null,
            "targetType": {"workoutTargetTypeId": 1, "workoutTargetTypeKey": "no.target", "displayOrder": 1},
            "targetValueOne": null, "targetValueTwo": null, "zoneNumber": null,
        });
        match s.end {
            End::Distance => {
                let m = s.meters.unwrap_or(0.0);
                if !(50.0..=60000.0).contains(&m) {
                    bail!("vzdálenost mimo rozsah: {m}");
                }
                v["endConditionValue"] = json!(m);
                v["preferredEndConditionUnit"] =
                    if m >= 1000.0 { json!({"unitId": 2, "unitKey": "kilometer", "factor": 100000}) } else { json!({"unitId": 1, "unitKey": "meter", "factor": 100}) };
                self.total += m * mult;
            }
            End::Time => {
                let t = s.seconds.unwrap_or(0.0);
                if !(5.0..=14400.0).contains(&t) {
                    bail!("čas mimo rozsah: {t}");
                }
                v["endConditionValue"] = json!(t);
            }
            _ => {}
        }
        if let (Some(f), Some(w)) = (s.pace_fast, s.pace_slow) {
            if !(150..=720).contains(&f) || !(150..=720).contains(&w) {
                bail!("tempo mimo rozsah: {}", fmt_pace(f));
            }
            let w = match s.pace_approx {
                Some(Approx::Plus) => OPEN_SLOW_LIMIT.max(f + 60),
                Some(Approx::About) if f == w => f + ABOUT_SLOWER,
                _ => w,
            };
            v["targetType"] = json!({"workoutTargetTypeId": 6, "workoutTargetTypeKey": "pace.zone", "displayOrder": 6});
            v["targetValueOne"] = json!(1000.0 / f as f64);
            v["targetValueTwo"] = json!(1000.0 / w as f64);
        } else if let Some(h) = hr {
            v["targetType"] = json!({"workoutTargetTypeId": 4, "workoutTargetTypeKey": "heart.rate.zone", "displayOrder": 4});
            if let Some(z) = h.get("zone") {
                v["zoneNumber"] = z.clone();
            } else {
                v["targetValueOne"] = h["low"].clone();
                v["targetValueTwo"] = h["high"].clone();
            }
        }
        Ok(v)
    }
}

/// JSON tréninku pro most (`POST /workouts`) z převedeného tréninku. Popis doplní `decide`.
pub fn garmin_workout(w: &Workout, zones: &[Zone]) -> Result<Value> {
    if w.steps.is_empty() {
        bail!("trénink bez kroků");
    }
    let mut b = Builder { zones, order: 0, group: 0, total: 0.0 };
    let mut steps = vec![];
    for s in &w.steps {
        if s.kind != Kind::Repeat {
            steps.push(b.exec(s, None, 1.0)?);
            continue;
        }
        let n = s.repeats.unwrap_or(0);
        if !(1..=50).contains(&n) || s.steps.is_empty() {
            bail!("neplatné opakování");
        }
        b.group += 1;
        b.order += 1;
        let (id, order) = (b.group, b.order);
        let children = s.steps.iter().map(|x| b.exec(x, Some(id), n as f64)).collect::<Result<Vec<_>>>()?;
        steps.push(json!({
            "type": "RepeatGroupDTO", "stepOrder": order,
            "stepType": {"stepTypeId": 6, "stepTypeKey": "repeat", "displayOrder": 6},
            "childStepId": id, "numberOfIterations": n,
            "endCondition": {"conditionTypeId": 7, "conditionTypeKey": "iterations", "displayOrder": 7, "displayable": false},
            "endConditionValue": n, "smartRepeat": false, "skipLastRestStep": false,
            "workoutSteps": children,
        }));
    }
    if b.total > 60000.0 {
        bail!("celková vzdálenost přesahuje 60 km");
    }
    let run = json!({"sportTypeId": 1, "sportTypeKey": "running", "displayOrder": 1});
    Ok(json!({
        "workoutName": w.name.chars().take(80).collect::<String>(),
        "description": "",
        "sportType": run,
        "workoutSegments": [{"segmentOrder": 1, "sportType": run, "workoutSteps": steps}],
    }))
}

/// Trénink v kalendáři Garminu.
#[derive(Debug, Clone, PartialEq)]
pub struct CalEntry {
    pub schedule_id: i64,
    pub workout_id: i64,
    pub date: String,
    pub description: String,
}

fn int(v: &Value, paths: &[&str]) -> Option<i64> {
    paths.iter().find_map(|p| match v.pointer(p)? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    })
}

/// Položky kalendáře (`GET /calendar`) s id naplánování, id tréninku, dnem a popisem.
pub fn cal_entries(v: &Value) -> Vec<CalEntry> {
    let items: &[Value] = match v {
        Value::Array(a) => a,
        Value::Object(o) => o.values().find_map(Value::as_array).map(Vec::as_slice).unwrap_or(&[]),
        _ => &[],
    };
    items
        .iter()
        .filter(|it| it.get("itemType").and_then(Value::as_str).is_none_or(|t| t == "workout"))
        .filter_map(|it| {
            let date = ["/calendarDate", "/date", "/scheduledDate"].iter().find_map(|p| it.pointer(p)?.as_str())?.get(..10)?.to_string();
            Some(CalEntry {
                schedule_id: int(it, &["/workoutScheduleId", "/scheduleId", "/id"])?,
                workout_id: int(it, &["/workout/workoutId", "/workoutId"])?,
                date,
                description: ["/workout/description", "/description"].iter().find_map(|p| it.pointer(p)?.as_str()).unwrap_or("").to_string(),
            })
        })
        .collect()
}

/// Značka `#r klíč.otisk.datum` z popisu (i starší `[radka:…:otisk:datum]` z n8n).
pub fn parse_marker(desc: &str) -> Option<(String, String, String)> {
    if let Some(i) = desc.find("#r ") {
        let mut it = desc[i + 3..].split_whitespace().next()?.splitn(3, '.');
        let (k, h, d) = (it.next()?, it.next()?, it.next()?);
        let d = d.get(..10)?;
        let hex = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit());
        if hex(k) && hex(h) && chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok() {
            return Some((k.into(), h.into(), d.into()));
        }
    }
    let i = desc.find("[radka:")?;
    let body = &desc[i + 7..desc[i..].find(']')? + i];
    let mut parts = body.rsplitn(3, ':');
    let (d, _h, key) = (parts.next()?, parts.next()?, parts.next()?);
    Some((hash(key), String::new(), d.to_string()))
}

/// Popis bez značky (text plánu, jak ho tam zapsal runlab nebo n8n).
fn plain(desc: &str) -> &str {
    let end = desc.find("#r ").or_else(|| desc.find("[radka:")).unwrap_or(desc.len());
    desc[..end].trim()
}

/// Trénink připravený k odeslání.
#[derive(Debug, Clone)]
pub struct Ready {
    pub plan_id: String,
    pub date: String,
    pub text: String,
    pub name: String,
    /// Otisk textu plánu, verze převodu a zón.
    pub hash: String,
    pub workout: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Create { date: String },
    /// `move_to` = nový den, jen když se změnil den v plánu (ruční přesun v Garminu se zachová).
    Update { workout_id: i64, schedule_id: i64, move_to: Option<String> },
    Skip(String),
}

/// Rozhodne pro každý trénink, co udělat (stejná pravidla jako n8n).
pub fn decide(plans: &[Ready], cal: &[CalEntry]) -> Vec<Action> {
    let mut used = std::collections::HashSet::new();
    plans
        .iter()
        .map(|p| {
            let key = hash(&p.plan_id);
            let own: Vec<&CalEntry> = cal.iter().filter(|e| parse_marker(&e.description).is_some_and(|m| m.0 == key)).collect();
            if own.len() > 1 {
                return Action::Skip(format!("v Garminu je víc tréninků pro {}, zkontroluj kalendář", p.date));
            }
            let found = match own.first() {
                Some(e) => Some((*e, parse_marker(&e.description).unwrap())),
                None => {
                    // převzetí tréninku z n8n: stejný den a jeho značka, nebo popis = text plánu
                    let prefix: String = p.text.chars().take(DESC_MAX).collect();
                    let cands: Vec<&CalEntry> = cal
                        .iter()
                        .filter(|e| !used.contains(&e.schedule_id))
                        .filter(|e| {
                            let m = parse_marker(&e.description);
                            let day = e.date == p.date || m.as_ref().is_some_and(|m| m.2 == p.date);
                            let foreign = m.as_ref().is_some_and(|m| m.0 != key);
                            day && (foreign || (!plain(&e.description).is_empty() && plain(&e.description) == prefix.trim()))
                        })
                        .collect();
                    if cands.len() > 1 {
                        return Action::Skip(format!("v Garminu je víc tréninků {} a nejde poznat, který je z plánu", p.date));
                    }
                    cands.first().map(|e| (*e, (key.clone(), String::new(), p.date.clone())))
                }
            };
            let Some((e, (_, h, d))) = found else { return Action::Create { date: p.date.clone() } };
            used.insert(e.schedule_id);
            if h == p.hash && d == p.date {
                return Action::Skip("beze změny".into());
            }
            Action::Update { workout_id: e.workout_id, schedule_id: e.schedule_id, move_to: (d != p.date && e.date != p.date).then(|| p.date.clone()) }
        })
        .collect()
}

/// Trénink s popisem: text plánu a značka.
pub fn with_marker(p: &Ready) -> Value {
    let mut w = p.workout.clone();
    let text: String = p.text.chars().take(DESC_MAX).collect();
    w["description"] = json!(format!("{text}\n\n#r {}.{}.{}", hash(&p.plan_id), p.hash, p.date));
    w
}

/// Zařízení pro `push`: jediné, nebo hlavní (primární) hodinky.
pub fn pick_device(v: &Value) -> Option<i64> {
    let list = v.as_array()?;
    let ids: Vec<(i64, bool)> = list
        .iter()
        .filter_map(|d| {
            let id = int(d, &["/deviceId", "/unitId"])?;
            let primary = ["/primaryActivityTrackerIndicator", "/primary", "/isPrimaryUser"].iter().any(|p| d.pointer(p).and_then(Value::as_bool) == Some(true));
            Some((id, primary))
        })
        .collect();
    match ids.as_slice() {
        [(id, _)] => Some(*id),
        _ => {
            let p: Vec<i64> = ids.iter().filter(|x| x.1).map(|x| x.0).collect();
            (p.len() == 1).then(|| p[0])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zones() -> Vec<Zone> {
        [(110.0, 129.0), (130.0, 144.0), (145.0, 154.0), (155.0, 164.0), (165.0, 185.0)]
            .iter()
            .enumerate()
            .map(|(i, (l, h))| Zone { n: i + 1, low: *l, high: *h })
            .collect()
    }

    #[test]
    fn otisk_jako_n8n() {
        // hodnota spočítaná původní funkcí v n8n (JS): ((h*33)^c)>>>0 od 5381
        assert_eq!(hash(""), "1505");
        assert_eq!(hash("a"), "2b5c4");
        assert_eq!(hash("ab"), "596e26");
        assert_eq!(hash("sheet:2026-12-29 ěš😀"), "76fa2b9");
    }

    #[test]
    fn json_treninku() {
        let w = Workout {
            name: "Intervaly".into(),
            steps: vec![
                Step::distance(Kind::Warmup, 2000.0).note("Z2"),
                Step::repeat(6, vec![Step::distance(Kind::Interval, 1000.0).pace(345, 345, None), Step::time(Kind::Rest, 120.0)]),
                Step::distance(Kind::Cooldown, 1000.0).pace(405, 405, Some(Approx::Plus)).note("volně"),
                Step::time(Kind::Interval, 2400.0).note("TF do 150, dýchání nosem"),
            ],
        };
        let v = garmin_workout(&w, &zones()).unwrap();
        let s = &v["workoutSegments"][0]["workoutSteps"];
        assert_eq!(s[0]["zoneNumber"], 2);
        assert_eq!(s[0]["description"], Value::Null, "Z2 je cíl, ne poznámka");
        assert_eq!(s[1]["type"], "RepeatGroupDTO");
        assert_eq!((s[1]["stepOrder"].as_u64(), s[1]["workoutSteps"][0]["stepOrder"].as_u64(), s[1]["workoutSteps"][1]["childStepId"].as_u64()), (Some(2), Some(3), Some(1)));
        assert!((s[1]["workoutSteps"][0]["targetValueOne"].as_f64().unwrap() - 1000.0 / 345.0).abs() < 1e-9);
        assert!((s[2]["targetValueTwo"].as_f64().unwrap() - 1000.0 / 600.0).abs() < 1e-9, "6:45+ = pomalá hranice 10:00");
        assert_eq!(s[2]["description"], "volně");
        assert_eq!((s[3]["targetValueOne"].as_f64(), s[3]["targetValueTwo"].as_u64()), (Some(145.0), Some(150)), "TF do 150 v Z3 = 145–150");
        assert_eq!(s[3]["description"], "dýchání nosem");
        assert!(garmin_workout(&Workout { name: "x".into(), steps: vec![Step::time(Kind::Interval, 60.0).note("TF do 250")] }, &zones()).is_err());
    }

    fn ready(id: &str, date: &str, text: &str, h: &str) -> Ready {
        Ready { plan_id: id.into(), date: date.into(), text: text.into(), name: "x".into(), hash: h.into(), workout: json!({}) }
    }

    #[test]
    fn rozhodnuti() {
        let p = ready("sheet:2030-01-02", "2030-01-02", "Volný běh 10km", "aa");
        let mine = format!("Volný běh 10km\n\n#r {}.aa.2030-01-02", hash("sheet:2030-01-02"));
        let e = |id: i64, date: &str, desc: &str| CalEntry { schedule_id: id, workout_id: id + 100, date: date.into(), description: desc.into() };
        assert_eq!(decide(std::slice::from_ref(&p), &[]), [Action::Create { date: "2030-01-02".into() }]);
        assert_eq!(decide(std::slice::from_ref(&p), &[e(1, "2030-01-02", &mine)]), [Action::Skip("beze změny".into())]);
        // jiný otisk → přepsat; ruční přesun v Garminu zůstane
        let old = mine.replace(".aa.", ".bb.");
        assert_eq!(decide(std::slice::from_ref(&p), &[e(1, "2030-01-03", &old)]), [Action::Update { workout_id: 101, schedule_id: 1, move_to: None }]);
        // změna dne v plánu → přesun
        let moved = mine.replace(".2030-01-02", ".2030-01-01");
        assert_eq!(decide(std::slice::from_ref(&p), &[e(1, "2030-01-01", &moved)]), [Action::Update { workout_id: 101, schedule_id: 1, move_to: Some("2030-01-02".into()) }]);
        // převzetí z n8n: cizí značka ve stejný den, nebo stejný text bez značky
        assert_eq!(decide(std::slice::from_ref(&p), &[e(2, "2030-01-02", "Volný běh 10km\n\n#r 1234.abcd.2030-01-02")]), [Action::Update { workout_id: 102, schedule_id: 2, move_to: None }]);
        assert_eq!(decide(std::slice::from_ref(&p), &[e(3, "2030-01-02", "Volný běh 10km")]), [Action::Update { workout_id: 103, schedule_id: 3, move_to: None }]);
        assert_eq!(decide(std::slice::from_ref(&p), &[e(4, "2030-01-02", "Můj vlastní trénink")]), [Action::Create { date: "2030-01-02".into() }], "cizí trénink bez značky nechá být");
        assert!(matches!(&decide(std::slice::from_ref(&p), &[e(5, "2030-01-02", "#r 1.2.2030-01-02"), e(6, "2030-01-02", "#r 3.4.2030-01-02")])[0], Action::Skip(r) if r.contains("víc")));
        // značka a popis
        let w = with_marker(&p);
        assert_eq!(parse_marker(w["description"].as_str().unwrap()), Some((hash("sheet:2030-01-02"), "aa".into(), "2030-01-02".into())));
        assert_eq!(parse_marker("x [radka:abc:ff:2030-01-02]"), Some((hash("abc"), String::new(), "2030-01-02".into())));
    }

    #[test]
    fn kalendar_a_zarizeni() {
        let v = json!([{"workoutScheduleId": 7, "calendarDate": "2030-01-02", "workout": {"workoutId": 70, "description": "x #r 1.2.2030-01-02"}},
            {"itemType": "activity", "id": 1, "date": "2030-01-02"}, {"workoutScheduleId": 8, "date": "2030-01-03", "workoutId": 80}]);
        let c = cal_entries(&v);
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].workout_id, c[0].description.as_str(), c[1].description.as_str()), (70, "x #r 1.2.2030-01-02", ""));
        assert_eq!(pick_device(&json!([{"deviceId": 5}])), Some(5));
        assert_eq!(pick_device(&json!([{"deviceId": 5}, {"deviceId": 6, "primaryActivityTrackerIndicator": true}])), Some(6));
        assert_eq!(pick_device(&json!([{"deviceId": 5}, {"deviceId": 6}])), None);
    }
}
