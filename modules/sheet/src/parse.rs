//! Převod listů trenérčiny tabulky na záznamy (formát: docs/sheet-format.md).
//!
//! Čisté funkce nad buňkami (`Vec<Vec<String>>`), bez úložiště. Tabulka je ručně psaná,
//! proto vše defenzivně: co nejde přečíst, se přeskočí a započítá do varování.
use chrono::{Datelike, Duration, NaiveDate, Weekday};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub type Grid = Vec<Vec<String>>;

/// Buňka jako oříznutý text; mimo rozsah prázdná.
pub fn cell(g: &Grid, r: usize, c: usize) -> &str {
    g.get(r).and_then(|row| row.get(c)).map(|s| s.trim()).unwrap_or("")
}

/// Malá písmena bez české diakritiky (pro porovnávání popisků).
pub fn norm(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' => 'a',
            'č' => 'c',
            'ď' => 'd',
            'é' | 'ě' => 'e',
            'í' => 'i',
            'ň' => 'n',
            'ó' => 'o',
            'ř' => 'r',
            'š' => 's',
            'ť' => 't',
            'ú' | 'ů' => 'u',
            'ý' => 'y',
            'ž' => 'z',
            c => c,
        })
        .collect()
}

/// Krátký identifikátor z textu (a-z, 0-9, pomlčky), nejvýš 40 znaků.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in norm(s).chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').chars().take(40).collect()
}

/// Číslo z textu: `10,5`, `2 500 Kč`, `2500,- Kč`. Bez číslic `None`.
pub fn number(s: &str) -> Option<f64> {
    let t: String = s.chars().filter(|c| c.is_ascii_digit() || *c == ',' || *c == '.' || *c == '-').collect();
    let t = t.trim_end_matches(['-', ',', '.']).trim_start_matches('-').replace(',', ".");
    if !t.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

/// Čas `h:mm:ss`, `mm:ss`; dvě části s první < 10 = `h:mm` (cílový čas maratonu `3:59`).
pub fn goal_time(s: &str) -> Option<f64> {
    let p: Vec<f64> = s.trim().split(':').map(|x| x.trim().parse::<f64>()).collect::<Result<_, _>>().ok()?;
    match p[..] {
        [h, m, sec] => Some(h * 3600.0 + m * 60.0 + sec),
        [a, b] if a < 10.0 => Some(a * 3600.0 + b * 60.0),
        [m, sec] => Some(m * 60.0 + sec),
        _ => None,
    }
}

pub fn weekday_index(day: &str) -> Option<i64> {
    Some(match norm(day).as_str() {
        "pondeli" | "po" => 0,
        "utery" | "ut" => 1,
        "streda" | "st" => 2,
        "ctvrtek" | "ct" => 3,
        "patek" | "pa" => 4,
        "sobota" | "so" => 5,
        "nedele" | "ne" => 6,
        _ => return None,
    })
}

/// Rok z názvu listu (`Tréninkový plán 2027` → 2027).
pub fn sheet_year(name: &str) -> Option<i32> {
    name.split(|c: char| !c.is_ascii_digit()).filter(|p| p.len() == 4).rev().find_map(|p| p.parse().ok())
}

/// Pondělí z rozsahu týdne `28/12 - 3/1` v listu daného roku. Rok se vybere tak, aby datum bylo
/// pondělí a co nejblíž listu (týden přes Nový rok patří do listu nového roku).
pub fn week_monday(range: &str, year: i32) -> Option<NaiveDate> {
    let first = range.split(['-', '–']).next()?.trim();
    let mut it = first.split(['/', '.']).map(|x| x.trim().parse::<u32>());
    let (d, m) = (it.next()?.ok()?, it.next()?.ok()?);
    let mid = NaiveDate::from_ymd_opt(year, 7, 1)?;
    [year - 1, year, year + 1]
        .into_iter()
        .filter_map(|y| NaiveDate::from_ymd_opt(y, m, d))
        .filter(|x| x.weekday() == Weekday::Mon)
        .min_by_key(|x| (*x - mid).num_days().abs())
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanDay {
    /// Den, kdy se trénink běží (po přesunu cílový den).
    pub date: NaiveDate,
    /// Den podle řádku tabulky; liší se od `date`, když skutečnost říká „přesun na neděli“ (#22).
    pub original: NaiveDate,
    pub text: String,
    pub actual: String,
    pub rpe: Option<f64>,
    pub comment: String,
}

/// List `Tréninkový plán RRRR`: sloupce A datum (rozsah, jen pondělí), C den, D plán,
/// E skutečnost, H RPE, I komentář. Prázdný plán = volno bez záznamu. Vrací dny a počet přeskočených řádků.
pub fn plan_sheet(name: &str, g: &Grid) -> (Vec<PlanDay>, usize) {
    let Some(year) = sheet_year(name) else { return (vec![], 0) };
    let (mut out, mut skipped) = (vec![], 0);
    let mut monday: Option<NaiveDate> = None;
    for r in 0..g.len() {
        let day = cell(g, r, 2);
        let Some(idx) = weekday_index(day) else { continue };
        if idx == 0 {
            monday = week_monday(cell(g, r, 0), year).or_else(|| monday.map(|m| m + Duration::days(7)));
        }
        let Some(m) = monday else {
            skipped += 1;
            continue;
        };
        let text = cell(g, r, 3).to_string();
        if text.is_empty() {
            continue;
        }
        let rpe = number(cell(g, r, 7)).filter(|v| (1.0..=10.0).contains(v));
        let original = m + Duration::days(idx);
        let actual = cell(g, r, 4);
        out.push(PlanDay {
            date: moved_to(actual).map_or(original, |t| m + Duration::days(t)),
            original,
            text,
            actual: cell(g, r, 4).to_string(),
            rpe,
            comment: cell(g, r, 8).to_string(),
        });
    }
    (out, skipped)
}

/// Přesun ve sloupci skutečnosti („přesun na neděli“, „posunuto na středu“): index cílového dne
/// v týdnu. Stejné pravidlo jako workflow tabulka → Notion v n8n, aby ID plánu i datum seděly.
pub fn moved_to(actual: &str) -> Option<i64> {
    let words: Vec<String> = norm(actual).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect();
    let start = words.iter().position(|w| w.starts_with("presun") || w.starts_with("posun"))?;
    // do 4 slov mezi slovesem a „na“ (např. „přesun kvůli práci na neděli“)
    let na = (start + 1..words.len().min(start + 6)).find(|&i| words[i] == "na")?;
    let day = words.get(na + 1)?;
    Some(match day.as_str() {
        "pondeli" => 0,
        "utery" => 1,
        "stredu" | "streda" => 2,
        "ctvrtek" => 3,
        "patek" => 4,
        "sobotu" | "sobota" => 5,
        "nedeli" | "nedele" => 6,
        _ => return None,
    })
}

/// Je ve skutečnosti přesun (i nejasný)? Takový den není „hotovo“.
pub fn is_move(actual: &str) -> bool {
    let n = norm(actual);
    n.contains("presun") || n.contains("posun")
}

/// Dotazník: tempa (`T5`, `T10`, `Thalf`, `Tmar`), PB, cíle a týdenní rozvrh jako položky profilu.
/// Sloupce A:B (osobní a zdravotní údaje) se vůbec nečtou.
pub fn questionnaire(g: &Grid) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let right = |r: usize, c: usize| (c + 1..g.get(r).map_or(0, Vec::len)).map(|k| cell(g, r, k)).find(|v| !v.is_empty());
    let mut schedule = serde_json::Map::new();
    for r in 0..g.len() {
        let width = g[r].len();
        for c in 2..width {
            let label = cell(g, r, c);
            match norm(label).as_str() {
                l @ ("t5" | "t10" | "thalf" | "tmar") => {
                    if let Some(v) = right(r, c) {
                        out.insert(format!("pace_{l}"), json!(v));
                    }
                }
                "cile spoluprace" | "cile" => {
                    let v = right(r, c).or_else(|| Some(cell(g, r + 1, c)).filter(|v| !v.is_empty()));
                    if let Some(v) = v {
                        out.insert("goals".into(), json!(v));
                    }
                }
                l if weekday_index(l).is_some() && l.len() == 2 && c > 2 => {
                    if let Some(v) = right(r, c) {
                        schedule.insert(label.to_uppercase(), json!(v));
                    }
                }
                _ => {}
            }
        }
        // PB: D vzdálenost, E čas, F tempo
        let (dist, time) = (cell(g, r, 3), cell(g, r, 4));
        if distance_m(dist).is_some() && goal_time(time).is_some() {
            out.insert(format!("pb_{}", slug(dist)), json!({"distance": dist, "time": time, "pace": cell(g, r, 5)}));
        }
    }
    if !schedule.is_empty() {
        out.insert("schedule".into(), Value::Object(schedule));
    }
    out
}

/// Vzdálenost z textu: maraton, půlmaraton, `10 km`, `10k`, `5km`.
pub fn distance_m(s: &str) -> Option<f64> {
    let n = norm(s);
    if n.contains("pulmaraton") || n.contains("1/2 maraton") || n.contains("half") {
        return Some(21_097.5);
    }
    if n.contains("maraton") || n.contains("marathon") {
        return Some(42_195.0);
    }
    let pos = n.find("km").or_else(|| n.find('k').filter(|i| n[..*i].ends_with(|c: char| c.is_ascii_digit())))?;
    let before = n[..pos].trim_end();
    let start = before.rfind(|c: char| !(c.is_ascii_digit() || c == ',' || c == '.')).map_or(0, |i| i + 1);
    number(&before[start..]).filter(|v| *v > 0.0 && *v < 400.0).map(|km| km * 1000.0)
}

/// Data z textu: `1.8.2026`, `1. 8.`, `1.-7.8.2026`, `1.8.-7.8.2026`, `1.8.2026 - 7.8.2026`.
/// Bez roku se vybere rok nejblíž k `today`. Vrací začátek a konec (u jednoho data stejné).
pub fn date_range(s: &str, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let t: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let parts: Vec<&str> = t.split(['-', '–']).filter(|p| !p.is_empty()).collect();
    let parse = |p: &str| -> Vec<Option<u32>> { p.split('.').filter(|x| !x.is_empty()).map(|x| x.parse().ok()).collect() };
    let (a, b) = match parts[..] {
        [one] => (parse(one), None),
        [x, y] => (parse(x), Some(parse(y))),
        _ => return None,
    };
    if a.iter().chain(b.iter().flatten()).any(Option::is_none) {
        return None;
    }
    let a: Vec<u32> = a.into_iter().flatten().collect();
    let b: Option<Vec<u32>> = b.map(|v| v.into_iter().flatten().collect());
    let end = b.clone().unwrap_or_else(|| a.clone());
    let (ed, em, ey) = (*end.first()?, *end.get(1)?, end.get(2).copied());
    let (sd, sm, sy) = (*a.first()?, a.get(1).copied().unwrap_or(em), a.get(2).copied().or(ey));
    let pick = |d: u32, m: u32, y: Option<u32>| -> Option<NaiveDate> {
        match y {
            Some(y) => NaiveDate::from_ymd_opt(if y < 100 { 2000 + y } else { y } as i32, m, d),
            None => [today.year() - 1, today.year(), today.year() + 1]
                .into_iter()
                .filter_map(|y| NaiveDate::from_ymd_opt(y, m, d))
                .min_by_key(|x| (*x - today).num_days().abs()),
        }
    };
    let end_d = pick(ed, em, ey)?;
    let mut start_d = pick(sd, sm, sy.or(Some(end_d.year() as u32)))?;
    if start_d > end_d {
        start_d = start_d.with_year(start_d.year() - 1)?; // 28.12.-3.1.2027
    }
    Some((start_d, end_d))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    Race { date: NaiveDate, name: String, distance_m: Option<f64>, goal_time_s: Option<f64>, note: String },
    Block { start: NaiveDate, end: NaiveDate, kind: &'static str, note: String },
}

/// List `Poznámky`: `typ/název | datum nebo rozsah | text`. Závod = text s `čas: …`.
pub fn notes(g: &Grid, today: NaiveDate) -> (Vec<Note>, usize) {
    let (mut out, mut skipped) = (vec![], 0);
    for r in 0..g.len() {
        let (name, when, text) = (cell(g, r, 0), cell(g, r, 1), cell(g, r, 2));
        if name.is_empty() && text.is_empty() {
            continue;
        }
        let Some((start, end)) = date_range(when, today) else {
            // řádky bez data počítáme, pokud v nich něco je (záhlaví ne)
            if !when.is_empty() && parse_norm_header(when) {
                skipped += 1;
            }
            continue;
        };
        let all = format!("{name} {text}");
        let n = norm(&all);
        if let Some(i) = n.find("cas:") {
            let after = &n[i + 4..];
            let tok: String = after.trim_start().chars().take_while(|c| c.is_ascii_digit() || *c == ':').collect();
            out.push(Note::Race {
                date: start,
                name: name.to_string(),
                distance_m: distance_m(&all),
                goal_time_s: goal_time(&tok),
                note: text.to_string(),
            });
        } else {
            let kind = if n.contains("dovol") {
                "vacation"
            } else if n.contains("sluzeb") || n.contains("pracovni cest") {
                "travel"
            } else if n.contains("nemoc") || n.contains("zraneni") {
                "illness"
            } else {
                "other"
            };
            let note = [name, text].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(": ");
            out.push(Note::Block { start, end, kind, note });
        }
    }
    (out, skipped)
}

fn parse_norm_header(when: &str) -> bool {
    !matches!(norm(when).as_str(), "datum" | "date" | "kdy" | "termin")
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expense {
    pub month: String,
    pub category: &'static str,
    pub amount: f64,
    pub paid: bool,
}

pub fn month_number(s: &str) -> Option<u32> {
    let n = norm(s);
    const M: [&str; 12] =
        ["leden", "unor", "brezen", "duben", "kveten", "cerven", "cervenec", "srpen", "zari", "rijen", "listopad", "prosinec"];
    // „červenec“ před „červen“
    M.iter().enumerate().rev().find(|(_, m)| n.starts_with(*m)).map(|(i, _)| i as u32 + 1)
}

/// List `Platby`: záhlaví s `Měsíc`, rok jen u prvního měsíce roku. Kategorie: plán, osobní trénink
/// (cena × počet), výživa. `Celkem` se nepoužívá (dopočítá se).
pub fn payments(g: &Grid) -> (Vec<Expense>, usize) {
    let Some(h) = (0..g.len()).find(|r| g[*r].iter().any(|c| norm(c) == "mesic")) else { return (vec![], 0) };
    let col = |names: &[&str]| g[h].iter().position(|c| names.contains(&norm(c).as_str()));
    let (c_year, c_month) = (col(&["rok"]), col(&["mesic"]));
    let (c_plan, c_personal, c_price, c_count, c_food, c_paid) = (
        col(&["mesicni plan"]),
        col(&["osobni trenink"]),
        col(&["cena"]),
        col(&["pocet"]),
        col(&["vyziva"]),
        col(&["placeno"]),
    );
    let get = |r: usize, c: Option<usize>| c.map(|c| cell(g, r, c)).unwrap_or("");
    let (mut out, mut skipped, mut year) = (vec![], 0, None::<i32>);
    for r in h + 1..g.len() {
        if let Some(y) = number(get(r, c_year)).map(|v| v as i32).filter(|y| (2000..2100).contains(y)) {
            year = Some(y);
        }
        let Some(m) = month_number(get(r, c_month)) else { continue };
        let Some(y) = year else {
            skipped += 1;
            continue;
        };
        let month = format!("{y}-{m:02}");
        let paid = get(r, c_paid).contains('✅') || matches!(norm(get(r, c_paid)).as_str(), "ano" | "x" | "true");
        let personal = match (number(get(r, c_price)), number(get(r, c_count))) {
            (Some(p), Some(n)) => Some(p * n),
            _ => number(get(r, c_personal)),
        };
        for (category, amount) in [("plan", number(get(r, c_plan))), ("osobni-trenink", personal), ("vyziva", number(get(r, c_food)))] {
            if let Some(a) = amount.filter(|a| *a > 0.0) {
                out.push(Expense { month: month.clone(), category, amount: a, paid });
            }
        }
    }
    (out, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(rows: &[&[&str]]) -> Grid {
        rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect()
    }
    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn pomocne() {
        assert_eq!(norm(" Čtvrtek "), "ctvrtek");
        assert_eq!(slug("Půlmaraton Praha 2026!"), "pulmaraton-praha-2026");
        assert_eq!(number("10,5"), Some(10.5));
        assert_eq!(number("2 500,- Kč"), Some(2500.0));
        assert_eq!(number("✅"), None);
        assert_eq!(goal_time("1:55:00"), Some(6900.0));
        assert_eq!(goal_time("3:59"), Some(14340.0));
        assert_eq!(goal_time("24:30"), Some(1470.0));
        assert_eq!(distance_m("Půlmaraton"), Some(21097.5));
        assert_eq!(distance_m("Maraton"), Some(42195.0));
        assert_eq!(distance_m("běh na 10 km"), Some(10000.0));
        assert_eq!(distance_m("10k"), Some(10000.0));
        assert_eq!(distance_m("park"), None);
        assert_eq!(month_number("Červenec"), Some(7));
        assert_eq!(month_number("červen"), Some(6));
    }

    #[test]
    fn tyden_pres_novy_rok() {
        assert_eq!(week_monday("28/12 - 3/1", 2027), Some(d(2026, 12, 28)));
        assert_eq!(week_monday("4/1 - 10/1", 2027), Some(d(2027, 1, 4)));
        assert_eq!(week_monday("27/12 - 2/1", 2027), Some(d(2027, 12, 27)));
        assert_eq!(week_monday("nesmysl", 2027), None);
    }

    #[test]
    fn plan() {
        let grid = g(&[
            &["Datum", "Týden", "Den", "Trénink - plán", "Trénink - skutečnost", "Ostatní", "Počet km", "RPE (1-10)", "Komentář"],
            &["28/12 - 3/1", "1", "Pondělí", "Volný běh 10km", "10 km, 5:40", "", "10,1", "4", "dobré"],
            &["", "", "Úterý", "", "", "", "", "", ""],
            &["", "", "Středa", "R2km, intervaly 6x1km (@5:45)", "", "", "", "", ""],
            &["", "", "Čtvrtek", "p", "", "", "", "99", ""],
            &["", "", "Celkem km", "", "", "", "20", "", ""],
            &["", "2", "Pondělí", "Volný běh 8km", "", "", "", "", ""],
        ]);
        let (days, skipped) = plan_sheet("Tréninkový plán 2027", &grid);
        assert_eq!(skipped, 0);
        assert_eq!(days.len(), 4, "prázdný den se přeskočí");
        assert_eq!(days[0], PlanDay { date: d(2026, 12, 28), original: d(2026, 12, 28), text: "Volný běh 10km".into(), actual: "10 km, 5:40".into(), rpe: Some(4.0), comment: "dobré".into() });
        assert_eq!(days[1].date, d(2026, 12, 30));
        assert_eq!(days[2].rpe, None, "RPE mimo 1–10 se zahodí");
        assert_eq!(days[3].date, d(2027, 1, 4), "pondělí bez rozsahu = předchozí + 7");
        assert!(plan_sheet("List bez roku", &grid).0.is_empty());
    }

    #[test]
    fn presun_dne() {
        assert_eq!(moved_to("přesun na neděli"), Some(6));
        assert_eq!(moved_to("Posunuto kvůli práci na středu"), Some(2));
        assert_eq!(moved_to("přesun na příští týden"), None, "nejasný cíl");
        assert_eq!(moved_to("10 km, 5:40"), None);
        assert!(is_move("přesun na příští týden") && !is_move("10 km"));
        let grid = g(&[
            &["", "", "Den", "Trénink - plán", "Trénink - skutečnost"],
            &["28/12 - 3/1", "1", "Pondělí", "Volný běh 10km", ""],
            &["", "", "Úterý", "Intervaly 6x1km", "přesun na čtvrtek"],
        ]);
        let (days, _) = plan_sheet("Tréninkový plán 2027", &grid);
        assert_eq!((days[1].original, days[1].date), (d(2026, 12, 29), d(2026, 12, 31)));
    }

    #[test]
    fn dotaznik() {
        let grid = g(&[
            &["Jméno", "Syntetický Běžec", "", "PB", "čas", "tempo", "", "Tempa", ""],
            &["Zdraví", "nic", "", "5 km", "24:30", "4:54", "", "T5", "4:50"],
            &["", "", "", "Půlmaraton", "1:55:00", "5:27", "", "Thalf", "5:35-5:40"],
            &["", "", "", "", "", "", "", "Tmar", "5:55"],
            &["", "", "Cíle spolupráce", "Půlmaraton pod 1:50"],
            &["", "", "Týdenní rozvrh", "PO", "volno", "ÚT", "intervaly"],
        ]);
        let q = questionnaire(&grid);
        assert_eq!(q["pace_t5"], json!("4:50"));
        assert_eq!(q["pace_thalf"], json!("5:35-5:40"));
        assert_eq!(q["pace_tmar"], json!("5:55"));
        assert_eq!(q["pb_5-km"]["time"], json!("24:30"));
        assert_eq!(q["pb_pulmaraton"]["pace"], json!("5:27"));
        assert_eq!(q["goals"], json!("Půlmaraton pod 1:50"));
        assert_eq!(q["schedule"]["PO"], json!("volno"));
        assert_eq!(q["schedule"]["ÚT"], json!("intervaly"));
        let all = serde_json::to_string(&q).unwrap();
        assert!(!all.contains("Syntetický Běžec") && !all.contains("nic"), "sloupce A:B se nečtou");
    }

    #[test]
    fn data_a_rozsahy() {
        let today = d(2026, 12, 22);
        assert_eq!(date_range("1.8.2026", today), Some((d(2026, 8, 1), d(2026, 8, 1))));
        assert_eq!(date_range("1.-7.8.2026", today), Some((d(2026, 8, 1), d(2026, 8, 7))));
        assert_eq!(date_range("1.8. - 7.8.2026", today), Some((d(2026, 8, 1), d(2026, 8, 7))));
        assert_eq!(date_range("28.12.-3.1.2027", today), Some((d(2026, 12, 28), d(2027, 1, 3))));
        assert_eq!(date_range("10. 1.", today), Some((d(2027, 1, 10), d(2027, 1, 10))), "bez roku nejbližší");
        assert_eq!(date_range("Datum", today), None);
        assert_eq!(date_range("31.2.2026", today), None);
    }

    #[test]
    fn poznamky() {
        let today = d(2026, 12, 22);
        let grid = g(&[
            &["Typ", "Datum", "Poznámka"],
            &["Půlmaraton Testov", "18.4.2027", "čas: 1:52:00, cíl"],
            &["Dovolená", "1.-7.8.2027", "hory"],
            &["Služební cesta", "3.3.2027 - 5.3.2027", ""],
            &["Něco", "jindy", "?"],
        ]);
        let (n, skipped) = notes(&grid, today);
        assert_eq!(skipped, 1, "řádek bez data (záhlaví se nepočítá)");
        assert_eq!(
            n[0],
            Note::Race { date: d(2027, 4, 18), name: "Půlmaraton Testov".into(), distance_m: Some(21097.5), goal_time_s: Some(6720.0), note: "čas: 1:52:00, cíl".into() }
        );
        assert_eq!(n[1], Note::Block { start: d(2027, 8, 1), end: d(2027, 8, 7), kind: "vacation", note: "Dovolená: hory".into() });
        assert!(matches!(n[2], Note::Block { kind: "travel", .. }));
    }

    #[test]
    fn platby() {
        let grid = g(&[
            &["Rok", "Měsíc", "Měsíční plán", "Osobní trénink", "cena", "počet", "VÝŽIVA", "Celkem", "Placeno"],
            &["2026", "Listopad", "1 500 Kč", "", "800", "2", "", "3 100", "✅"],
            &["", "Prosinec", "1 500 Kč", "", "", "", "900", "2 400", ""],
            &["2027", "Leden", "", "", "", "", "", "", ""],
        ]);
        let (e, skipped) = payments(&grid);
        assert_eq!(skipped, 0);
        assert_eq!(e.len(), 4);
        assert_eq!(e[0], Expense { month: "2026-11".into(), category: "plan", amount: 1500.0, paid: true });
        assert_eq!(e[1], Expense { month: "2026-11".into(), category: "osobni-trenink", amount: 1600.0, paid: true });
        assert_eq!(e[3], Expense { month: "2026-12".into(), category: "vyziva", amount: 900.0, paid: false });
    }
}
