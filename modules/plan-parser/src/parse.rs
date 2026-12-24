//! Deterministický převod zápisu trenérky na strukturovaný trénink (#29), bez LLM.
//!
//! Zápis se rozdělí na části (čárka, nový řádek, ` + `; ne uvnitř závorek) a každá část se
//! rozpozná podle vzorů z docs/sheet-format.md: rozklus `R2km`, protažení a ABC, rovinky,
//! intervaly `2x8x400m (@5:30-5:20) s p-1min`, `po sérii 3min`, volný běh, fartlek
//! `… a v tom 10x2min (@5:30) - 2min mkl`, střídavý běh `1km volně - 1km tempo …`, výklus `V2km`.
//! Co nejde převést jednoznačně, vrací `Err(důvod)` a trénink jde ke kontrole; nic se nedomýšlí.
//! Pravidla (dolní hodnota rozsahu, tempo `6:45+`, `cca 7:00`, doplnění fartleku) jsou stejná
//! jako v dosavadním převodu v n8n, aby hodinky dostaly stejné tréninky.
use regex::Regex;
use runlab_core::workout::{Approx, End, Kind, Step, Workout};
use std::sync::LazyLock;

type R<T> = Result<T, String>;

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pat).unwrap());
    };
}

const NUM: &str = r"\d+(?:[.,]\d+)?";
re!(PACE, r"(?i)(?:@\s*(?:T[\w/]*\s*~\s*)?|~\s*|\(\s*(?:cca\s*)?|cca\s*)(\d{1,2}):([0-5]\d)(?:\s*[-–]\s*(\d{1,2}):([0-5]\d))?(\+)?");
re!(ANY_TIME, r"(\d{1,2}):([0-5]\d)");
re!(PAREN, r"\(([^()]*)\)");
re!(REVIEW, r"(?i)\bvar(?:ianta)?\.?\s*\d|osobn[íi]\s+tr[ée]nink|\btest\b|z[áa]vod\b|\bnemoc|^\s*volno|konzultac|^\s*fyzio|odlet|pl[áa]n p[řr]iprav|\d{1,2}:\d{2}\s*h\b");
re!(ALT, r"\S\s+/\s+\S");
re!(WARM_COOL, &format!(r"(?i)^(R|V)\s*({NUM})(?:\s*[-–]\s*({NUM}))?\s*(km|min)\.?$"));
re!(STRETCH, r"(?i)^(?:prot\.?|prota[žz]en[íi]|ABC(?:\s+\d+\s*min)?(?:\s+do\s+kopce)?|DS|dynamick[ýy] stre[čc]ink)\.?$");
re!(AFTER_SET, r"(?i)^po\s+s[ée]rii\s+(.+)$");
re!(PAUSE, r"(?i)^pauza\s+(.+)$");
re!(HEAD, &format!(r"(?i)^(?P<label>(?:[\p{{L}}-]+\s+)*?(?:b[ěe]h|run|rozklus|fartlek))\s+(?P<upto>do\s+)?(?P<a>{NUM})(?:\s*[-–]\s*(?P<b>{NUM}))?\s*(?P<unit>km|min)\b(?P<rest>.*)$"));
re!(HEAD_BARE, r"(?i)^(?P<label>(?:[\p{L}-]+\s+)*?(?:b[ěe]h|run))\s*(?P<rest>\(.*\))?\s*\??$");
re!(INTERVAL, &format!(r"(?i)^(?:(?P<label>[\p{{L}} .]+):\s*)?(?:(?P<sets>\d+)\s*x\s*)?(?P<reps>\d+)(?:\s*[-–]\s*(?P<reps2>\d+))?\s*x\s*(?:(?P<len>{NUM})(?::(?P<sec>[0-5]\d))?\s*(?P<unit>km|m+|min|s)?\b)?(?P<rest>.*)$"));
re!(SINGLE, &format!(r"(?i)^(?P<label>tempov\w*(?:\s+b[ěe]h)?\s+)?(?P<a>{NUM})(?:\s*[-–]\s*(?P<b>{NUM}))?\s*(?P<unit>km|min)\b(?P<rest>.*)$"));
re!(SEQ_ITEM, &format!(r"(?i)^(?P<a>{NUM})?\s*(?P<unit>km|min)\s*(?P<what>voln\w*|tempo\w*|tempov\w*|lehce\w*)?(?P<rest>.*)$"));
re!(ALTERNATE, r"(?i)a\s+takhle\s+st[řr][íi]dat\s+(\d+)\s*x(?P<end>.*)$");
re!(T_PAUSE, r"(?i)(?:s\s+)?p\s*-\s*(\d+(?::[0-5]\d)?\s*(?:min|s)?)");
re!(T_REC, r"(?i)(?:\bs\b|\bse\b|[-–])\s*(\d+(?::[0-5]\d)?\s*(?:min|s)?)\s*(mkl|mch|chkl|voln\w*)");
re!(LAP_REC, r"(?i)\bs\s+(mch/mkl|mkl/mch|mkl|mch|chkl)\b(?:\s*(\d+)\s*m?\b)?");
re!(EXTRA, r"(?i)^(?:pak\s+)?(posilov[áa]n[íi]|posilko|veslo\w*|cyklistik\w*|kolo|stre[čc]ink|prota[žz]en[íi])\b.*$");

/// Výsledek převodu: trénink a poznámky ze zápisu, které nejsou krokem (PS:…, volitelné části).
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    pub workout: Workout,
    pub notes: Vec<String>,
}

fn num(s: &str) -> f64 {
    s.replace(',', ".").parse().unwrap_or(0.0)
}

fn range_note(a: &str, b: Option<&str>, unit: &str, upto: bool) -> Option<String> {
    let u = if unit.eq_ignore_ascii_case("min") { "min" } else { "km" };
    match b {
        Some(b) => Some(format!("{a}-{b} {u}")),
        None if upto => Some(format!("do {a} {u}")),
        None => None,
    }
}

/// Délka `2:00`, `2min`, `30s`, `90` (s) → sekundy.
fn secs(s: &str) -> Option<f64> {
    let s = s.trim().to_lowercase();
    if let Some((m, sec)) = s.trim_end_matches("min").trim().split_once(':') {
        return Some(m.trim().parse::<f64>().ok()? * 60.0 + sec.trim().parse::<f64>().ok()?);
    }
    if let Some(m) = s.strip_suffix("min") {
        return Some(m.trim().parse::<f64>().ok()? * 60.0);
    }
    if let Some(x) = s.strip_suffix('s') {
        return x.trim().parse().ok();
    }
    None
}

/// První tempo v textu: (rychlejší, pomalejší, přibližnost).
fn pace(s: &str) -> Option<(u32, u32, Option<Approx>)> {
    let c = PACE.captures(s)?;
    let a = c[1].parse::<u32>().ok()? * 60 + c[2].parse::<u32>().ok()?;
    let b = match (c.get(3), c.get(4)) {
        (Some(m), Some(x)) => m.as_str().parse::<u32>().ok()? * 60 + x.as_str().parse::<u32>().ok()?,
        _ => a,
    };
    let approx = if c.get(5).is_some() {
        Some(Approx::Plus)
    } else if c[0].to_lowercase().contains("cca") && a == b {
        Some(Approx::About)
    } else {
        None
    };
    Some((a.min(b), a.max(b), approx))
}

fn with_pace(step: Step, s: &str) -> Step {
    match pace(s) {
        Some((f, w, a)) => step.pace(f, w, a),
        None => step,
    }
}

/// Rozdělí text na části podle `,` `;` nového řádku a ` + `, ne uvnitř závorek.
fn split(text: &str) -> Vec<String> {
    let (mut out, mut cur, mut depth) = (vec![], String::new(), 0i32);
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        let plus = c == '+' && depth == 0 && i > 0 && chars[i - 1].is_whitespace() && chars.get(i + 1).is_some_and(|n| n.is_whitespace());
        // desetinná čárka (20,27km) není oddělovač
        let decimal = c == ',' && i > 0 && chars[i - 1].is_ascii_digit() && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit());
        if depth == 0 && ((c == ',' && !decimal) || c == ';' || c == '\n' || plus) {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
        i += 1;
    }
    out.push(cur);
    out.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// Meziklus/pauza za opakováním (`s p-2min`, `- 2min mkl`, `s mkl`, `s mch 100`).
fn recovery(rest: &str) -> Option<Step> {
    if let Some(c) = T_PAUSE.captures(rest) {
        return secs(&c[1]).map(|t| Step::time(Kind::Rest, t));
    }
    if let Some(c) = T_REC.captures(rest) {
        let t = secs(&c[1]).or_else(|| c[1].trim().parse::<f64>().ok().map(|m| m * 60.0))?;
        let note = match c[2].to_lowercase().as_str() {
            "mch" => "chůze",
            "chkl" => "chůze/klus",
            x if x.starts_with("voln") => "volně",
            _ => "",
        };
        return Some(Step::time(Kind::Recovery, t).note(note));
    }
    if let Some(c) = LAP_REC.captures(rest) {
        let note = match c[1].to_lowercase().as_str() {
            "mch" => "chůze",
            "mkl" => "",
            _ => "chůze/klus",
        };
        let base = match c.get(2).and_then(|m| m.as_str().parse::<f64>().ok()) {
            Some(m) if m >= 50.0 => Step::distance(Kind::Recovery, m),
            _ => Step::lap(Kind::Recovery),
        };
        return Some(base.note(note));
    }
    None
}

/// Poznámky ze závorek, které nejsou tempem.
fn paren_notes(s: &str) -> Vec<String> {
    PAREN
        .captures_iter(s)
        .map(|c| c[1].trim().to_string())
        .filter(|n| !n.is_empty() && pace(&format!("({n})")).is_none())
        .collect()
}

#[derive(Default)]
struct State {
    steps: Vec<Step>,
    /// Indexy kroků „pauza po sérii“, které ještě čekají na délku z `po sérii …`.
    gaps: Vec<usize>,
    notes: Vec<String>,
    name: Option<String>,
    /// Hlavní část byl volný běh (do poznámky Z2, pokud v zápisu není jiný cíl tepu).
    free_run: bool,
    /// Složené opakování `4x(1000m @5:30 - 600m @5:25 - 200m @5:20)`, čeká na pauzy z dalších částí.
    group: Option<Group>,
}

/// Složené opakování: úseky, pauzy po jednotlivých úsecích (`1:30 po 600`), pauza na konci
/// opakování (`s p-2min` u souvislého úseku) a po sérii (`3min po sérii`).
struct Group {
    reps: u32,
    items: Vec<Step>,
    pauses: Vec<Option<Step>>,
    end: Option<Step>,
    series: Option<Step>,
    note: Option<String>,
    /// Úseky spojené `+` (bez pauzy mezi sebou).
    plus: bool,
}

impl Group {
    fn pause_after(&mut self, len: f64, step: Step) -> R<()> {
        let i = (0..self.items.len())
            .find(|&i| self.pauses[i].is_none() && self.items[i].meters.is_some_and(|m| (m - len).abs() < 1.0))
            .ok_or_else(|| format!("pauza po {len} m, ale takový úsek v opakování není"))?;
        self.pauses[i] = Some(step);
        Ok(())
    }
    fn build(self) -> R<Step> {
        if !self.plus && self.end.is_none() && self.pauses.iter().all(Option::is_none) {
            return Err("chybí pauza ve složeném opakování".into());
        }
        let mut steps = vec![];
        for (it, p) in self.items.into_iter().zip(self.pauses) {
            steps.push(it);
            steps.extend(p);
        }
        steps.extend(self.end);
        steps.extend(self.series);
        let r = Step::repeat(self.reps, steps);
        Ok(match self.note {
            Some(n) => r.note(n),
            None => r,
        })
    }
}

impl State {
    fn push_note_last(&mut self, n: &str) -> bool {
        match self.steps.last_mut() {
            Some(last) => {
                let s = std::mem::replace(last, Step::lap(Kind::Other));
                *last = s.note(n);
                true
            }
            None => false,
        }
    }
}

re!(GROUP_HEAD, &format!(r"(?i)^(?:(?P<label>[\p{{L}} .]+):\s*)?(?P<reps>\d+)\s*x\s*(?:(?P<len>{NUM})\s*(?P<unit>km|m|min)\s*)?(?P<tail>[(]|rozlo[žz]en\w*:)"));
re!(GROUP_ITEM, &format!(r"(?i)^(?P<len>{NUM})\s*(?P<unit>km|m|min|s)?\b(?P<rest>.*)$"));
re!(PO_LEN, &format!(r"(?i)p\s*-\s*(\d+(?::[0-5]\d)?\s*(?:min|s)?)\s+po\s+({NUM}\s*(?:km|m)?)"));
re!(PO_SEG, &format!(r"(?i)^(?:pauza\s+)?(\d+(?::[0-5]\d)?\s*(?:min|s)?)\s+po\s+(s[ée]rii|{NUM}\s*(?:km|m)?)$"));

fn len_m(s: &str) -> f64 {
    let l = s.trim().to_lowercase();
    let v = num(l.trim_end_matches("km").trim_end_matches('m').trim());
    if l.ends_with("km") || v < 50.0 { v * 1000.0 } else { v }
}

fn pause_secs(t: &str) -> Option<f64> {
    secs(t).or_else(|| secs(&format!("{}min", t.trim())))
}

/// Složené opakování: `4x(1000m @5:30 - 600m @5:25 - 200m @5:20) s p-2min po 1000m`,
/// `6x5min (4min @5:25 + 1min @5:10) s p-2min`, `5x1600m rozloženě: 800m @… - 600m @… - 200m @… s p-2min`.
fn group(seg: &str, st: &mut State) -> R<bool> {
    let Some(c) = GROUP_HEAD.captures(seg) else { return Ok(false) };
    let reps: u32 = c["reps"].parse().unwrap_or(0);
    let after = &seg[c.name("tail").unwrap().start()..];
    let (list, rest) = if after.starts_with('(') {
        let mut depth = 0;
        let mut end = None;
        for (i, ch) in after.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(e) = end else { return Ok(false) };
        (after[1..e].to_string(), after[e + 1..].to_string())
    } else {
        let body = after.split_once(':').map(|x| x.1).unwrap_or("");
        match T_PAUSE.find(body) {
            Some(m) => (body[..m.start()].to_string(), body[m.start()..].to_string()),
            None => (body.to_string(), String::new()),
        }
    };
    let plus = list.contains(" + ") || list.contains('+');
    let parts: Vec<&str> = if plus { list.split('+').collect() } else { list.split(" - ").collect() };
    if parts.len() < 2 || !parts.iter().all(|p| GROUP_ITEM.is_match(p.trim())) {
        return Ok(false); // jen tempo v závorce, např. 6x1km (@5:45)
    }
    if !(1..=50).contains(&reps) {
        return Err(format!("neplatný počet opakování: {reps}"));
    }
    let mut items = vec![];
    for p in &parts {
        let ic = GROUP_ITEM.captures(p.trim()).unwrap();
        let v = num(&ic["len"]);
        let r = ic.name("rest").map(|m| m.as_str()).unwrap_or("");
        if r.contains('@') && pace(r).is_none() {
            return Err(format!("tempo bez čísla: «{}»", p.trim()));
        }
        let step = match ic.name("unit").map(|m| m.as_str().to_lowercase()).as_deref() {
            Some("km") => Step::distance(Kind::Interval, v * 1000.0),
            Some("min") => Step::time(Kind::Interval, v * 60.0),
            Some("s") => Step::time(Kind::Interval, v),
            _ => Step::distance(Kind::Interval, if v < 50.0 { v * 1000.0 } else { v }),
        };
        items.push(with_pace(step, r));
    }
    let n = items.len();
    let mut g = Group { reps, items, pauses: vec![None; n], end: None, series: None, note: None, plus };
    if let Some(pc) = PO_LEN.captures(&rest) {
        let t = pause_secs(&pc[1]).ok_or_else(|| format!("neznámá pauza «{}»", &pc[0]))?;
        g.pause_after(len_m(&pc[2]), Step::time(Kind::Rest, t))?;
    } else if let Some(r) = recovery(&rest) {
        let notes = paren_notes(&rest);
        let mut r = r;
        for x in notes {
            r = r.note(x);
        }
        g.end = Some(r);
    }
    if st.name.is_none() {
        let label = c.name("label").map(|m| m.as_str().trim().to_lowercase()).unwrap_or_default();
        let what = if label.contains("kop") { "Kopce" } else { "Intervaly" };
        st.name = Some(match (c.name("len"), c.name("unit")) {
            (Some(l), Some(u)) => format!("{what} {reps}×{}{}", l.as_str(), u.as_str()),
            _ => format!("{what} {reps}× složené"),
        });
    }
    flush_group(st)?;
    st.group = Some(g);
    Ok(true)
}

fn flush_group(st: &mut State) -> R<()> {
    if let Some(g) = st.group.take() {
        st.steps.push(g.build()?);
    }
    Ok(())
}

/// Opakování podle zápisu `[S x] N[-M] x délka … [tempo] [meziklus]`.
fn interval(seg: &str, st: &mut State, inner: bool) -> R<Option<Vec<Step>>> {
    let Some(c) = INTERVAL.captures(seg) else { return Ok(None) };
    let label = c.name("label").map(|m| m.as_str().trim().to_lowercase()).unwrap_or_default();
    let rest = c.name("rest").map(|m| m.as_str()).unwrap_or("");
    let rest_l = rest.to_lowercase();
    let rov = rest_l.contains("rov") || label.contains("rovink");
    let reps: u32 = c["reps"].parse().map_err(|_| "neplatný počet opakování".to_string())?;
    if !(1..=50).contains(&reps) {
        return Err(format!("neplatný počet opakování: {reps}"));
    }
    let mut note = vec![];
    if let Some(b) = c.name("reps2") {
        note.push(format!("{}-{}x", reps, b.as_str()));
    }
    // délka úseku
    let mut work = match (c.name("len"), c.name("sec"), c.name("unit").map(|m| m.as_str().to_lowercase())) {
        (Some(l), Some(s), _) => Step::time(Kind::Interval, num(l.as_str()) * 60.0 + num(s.as_str())),
        (Some(l), None, Some(u)) if u == "min" => Step::time(Kind::Interval, num(l.as_str()) * 60.0),
        (Some(l), None, Some(u)) if u == "s" => Step::time(Kind::Interval, num(l.as_str())),
        (Some(l), None, Some(u)) if u == "km" => Step::distance(Kind::Interval, num(l.as_str()) * 1000.0),
        (Some(l), None, Some(_)) => Step::distance(Kind::Interval, num(l.as_str())),
        (Some(l), None, None) if num(l.as_str()) >= 100.0 => Step::distance(Kind::Interval, num(l.as_str())),
        (None, _, _) if rov => Step::distance(Kind::Interval, 100.0),
        _ => return Ok(None),
    };
    if rest.contains('+') && PAREN.is_match(rest) {
        return Err(format!("složený úsek: «{seg}»"));
    }
    if rest.contains('@') && pace(rest).is_none() {
        return Err(format!("tempo bez čísla: «{seg}»"));
    }
    work = with_pace(work, rest);
    if rov {
        work = work.note("rovinka");
    }
    if label.contains("kop") || rest_l.contains("kop") {
        work = work.note("do kopce");
    }
    if rest_l.contains("dle pocitu") || rest_l.contains("podle pocitu") {
        work = work.note("zrychlení dle pocitu");
    }
    let rec = match recovery(rest) {
        Some(r) => r,
        None if rov => Step::lap(Kind::Recovery),
        // „Long run 20km a v tom 4x10min tempově“: klus mezi úseky dopočítá `head` z celkové délky
        None if inner => Step::lap(Kind::Recovery).note(GAP),
        None => return Err(format!("chybí pauza nebo meziklus: «{seg}»")),
    };
    let mut rep = Step::repeat(reps, vec![work, rec]);
    if label.contains("bonus") {
        rep = rep.note("bonus");
    }
    for n in note {
        rep = rep.note(n);
    }
    if st.name.is_none() && !rov {
        let what = if label.contains("kop") { "Kopce" } else { "Intervaly" };
        let len = c.name("len").map(|m| m.as_str()).unwrap_or("");
        let unit = c.name("unit").map(|m| m.as_str()).unwrap_or("");
        let sets = c.name("sets").map(|m| format!("{}×", m.as_str())).unwrap_or_default();
        st.name = Some(format!("{what} {sets}{reps}×{len}{}{unit}", c.name("sec").map(|s| format!(":{}", s.as_str())).unwrap_or_default()));
    }
    let sets: u32 = c.name("sets").and_then(|m| m.as_str().parse().ok()).unwrap_or(1);
    if !(1..=10).contains(&sets) {
        return Err(format!("neplatný počet sérií: {sets}"));
    }
    let mut out = vec![];
    for i in 0..sets {
        if i > 0 {
            out.push(Step::lap(Kind::Rest).note("po sérii"));
        }
        out.push(rep.clone());
    }
    Ok(Some(out))
}

/// `po sérii 3min`, `po sérii 2-3min`, `po sérii mch`.
fn gap_step(what: &str) -> R<Step> {
    let w = what.trim().to_lowercase();
    if w.starts_with("mch") || w.contains("chůz") {
        return Ok(Step::lap(Kind::Rest).note("chůze po sérii"));
    }
    if let Some((a, b)) = w.split_once('-') {
        let t = secs(&format!("{}min", a.trim())).ok_or_else(|| format!("neznámá pauza po sérii: «{what}»"))?;
        return Ok(Step::time(Kind::Rest, t).note(format!("po sérii {}-{} min", a.trim(), b.trim().trim_end_matches("min").trim())));
    }
    let walk = w.ends_with("mch") || w.ends_with("chůze");
    let w = w.trim_end_matches("mch").trim_end_matches("chůze").trim();
    let t = pause_secs(w).ok_or_else(|| format!("neznámá pauza po sérii: «{what}»"))?;
    Ok(Step::time(Kind::Rest, t).note(if walk { "chůze po sérii" } else { "po sérii" }))
}

/// Úseky za dvojtečkou: `2km volně - 5km tempo (@6:20) - …`, `1km volně (cca 6:45+) - 1km tempo (5:40-5:35) a takhle střídat 6x a končit volným km`.
fn sequence(s: &str) -> R<Vec<Step>> {
    let (body, alt) = match ALTERNATE.captures(s) {
        Some(c) => (&s[..c.get(0).unwrap().start()], Some((c[1].parse::<u32>().unwrap_or(0), c["end"].to_lowercase()))),
        None => (s, None),
    };
    let mut items = vec![];
    for part in body.split(" - ").map(str::trim).filter(|p| !p.is_empty()) {
        let c = SEQ_ITEM.captures(part).ok_or_else(|| format!("nerozumím úseku «{part}»"))?;
        let a = c.name("a").map(|m| num(m.as_str())).unwrap_or(1.0);
        let what = c.name("what").map(|m| m.as_str().to_lowercase()).unwrap_or_default();
        let kind = if what.starts_with("voln") || what.starts_with("lehce") { Kind::Recovery } else if what.starts_with("tempo") || what.starts_with("tempov") { Kind::Interval } else {
            return Err(format!("nevím, jestli je úsek volně nebo v tempu: «{part}»"));
        };
        let step = if c["unit"].eq_ignore_ascii_case("km") { Step::distance(kind, a * 1000.0) } else { Step::time(kind, a * 60.0) };
        let step = with_pace(step, part).note(if kind == Kind::Recovery { "volně" } else { "tempo" });
        items.push(step);
    }
    if items.is_empty() {
        return Err("prázdný střídavý běh".into());
    }
    if let Some((n, end)) = alt {
        if !(1..=50).contains(&n) {
            return Err(format!("neplatný počet střídání: {n}"));
        }
        let mut out = vec![Step::repeat(n, items.clone())];
        if end.contains("končit") || end.contains("koncit") {
            let easy = items.iter().find(|s| s.kind == Kind::Recovery).cloned().ok_or("chybí volný úsek na konec")?;
            out.push(Step { kind: Kind::Cooldown, ..easy });
        }
        return Ok(out);
    }
    // A B A B … A → opakování a závěrečné A
    let n = items.len();
    if n >= 5 && n % 2 == 1 && (2..n).all(|i| items[i] == items[i % 2]) {
        let last = Step { kind: Kind::Cooldown, ..items[0].clone() };
        return Ok(vec![Step::repeat((n / 2) as u32, vec![items[0].clone(), items[1].clone()]), last]);
    }
    if items[0].kind == Kind::Recovery {
        items[0].kind = Kind::Warmup;
    }
    if let Some(l) = items.last_mut().filter(|l| l.kind == Kind::Recovery) {
        l.kind = Kind::Cooldown;
    }
    Ok(items)
}

/// Značka meziklusu, který v zápisu chybí a dopočítá se z celkové délky běhu.
const GAP: &str = "klus mezi úseky";

/// „Long run 20km a v tom 4x10min tempově“ bez meziklusu: zbytek délky v Z2 rovnoměrně
/// před úseky a mezi ně (poslední klus je zároveň výklus).
fn spread_gaps(total_m: f64, mut steps: Vec<Step>, total_label: &str) -> R<Vec<Step>> {
    let est: f64 = steps.iter().map(|s| s.est_meters(420.0)).sum();
    let reps: u32 = steps.iter().filter(|s| s.kind == Kind::Repeat).map(|s| s.repeats.unwrap_or(1)).sum();
    let rest = total_m - est;
    let gap = (rest / (reps + 1) as f64 / 100.0).round() * 100.0;
    if reps == 0 || gap < 400.0 {
        return Err(format!("úseky se do {total_label} nevejdou s klusem mezi nimi"));
    }
    for r in steps.iter_mut() {
        for x in r.steps.iter_mut().filter(|x| x.note.as_deref() == Some(GAP)) {
            *x = Step::distance(Kind::Recovery, gap).note("Z2 klus");
        }
    }
    let wu = ((rest - gap * reps as f64) / 100.0).round() * 100.0;
    let mut out = vec![Step::distance(Kind::Warmup, wu).note(format!("Z2 rozklus, klus dopočten do {total_label}"))];
    out.extend(steps);
    Ok(out)
}

/// Fartlek a „… Nkm a v tom …“: rozklus a výklus se dopočítají do celkové délky (jako v n8n).
fn fill_total(total_m: f64, inner: Vec<Step>, total_label: &str) -> Vec<Step> {
    const WARMUP: f64 = 2000.0;
    let est: f64 = inner.iter().map(|s| s.est_meters(420.0)).sum();
    let rest = total_m - est;
    if rest < 600.0 {
        return inner;
    }
    let wu = WARMUP.min((rest * 0.6 / 100.0).round() * 100.0);
    let cd = ((rest - wu) / 100.0).round() * 100.0;
    let mut out = vec![Step::distance(Kind::Warmup, wu).note("Z2 rozklus")];
    out.extend(inner);
    if cd >= 100.0 {
        out.push(Step::distance(Kind::Cooldown, cd).note(format!("Z2 výklus, dopočteno do {total_label}")));
    }
    out
}

fn head(seg: &str, st: &mut State) -> R<bool> {
    if let Some(c) = HEAD_BARE.captures(seg) {
        // „Volný běh“ bez délky: 10 km (jako v n8n)
        let label = c["label"].trim().to_string();
        if !label.to_lowercase().contains("voln") {
            return Err(format!("chybí délka běhu: «{seg}»"));
        }
        let optional = seg.trim_end().ends_with('?');
        let mut s = Step::distance(Kind::Warmup, 10000.0).note(format!("Z2 volný běh{}, délka 10 km doplněna", if optional { ", volitelný" } else { "" }));
        for n in c.name("rest").map(|r| paren_notes(r.as_str())).unwrap_or_default() {
            s = s.note(n);
        }
        st.steps.push(s);
        st.name.get_or_insert(label);
        return Ok(true);
    }
    let Some(c) = HEAD.captures(seg) else { return Ok(false) };
    let label = c["label"].trim().to_string();
    let label_l = label.to_lowercase();
    let (a, b, unit) = (c["a"].to_string(), c.name("b").map(|m| m.as_str().to_string()), c["unit"].to_lowercase());
    let amount = num(&a);
    let rest = c.name("rest").map(|m| m.as_str()).unwrap_or("").trim().to_string();
    let km = unit == "km";
    let total_label = format!("{a}{}", if km { " km" } else { " min" });
    st.name.get_or_insert_with(|| format!("{label} {}", range_note(&a, b.as_deref(), &unit, c.name("upto").is_some()).unwrap_or(total_label.clone())));

    // úseky za dvojtečkou
    if let Some(seq) = rest.strip_prefix(':') {
        st.steps.extend(sequence(seq.trim())?);
        return Ok(true);
    }
    // „a v tom …“
    let (main_rest, inner) = match rest.to_lowercase().find("a v tom") {
        Some(i) => (rest[..i].trim().to_string(), Some(rest[i + "a v tom".len()..].trim().to_string())),
        None => (rest.clone(), None),
    };
    if let Some(inner) = inner {
        if !km {
            return Err(format!("celková délka v minutách s úseky uvnitř: «{seg}»"));
        }
        let mut sub = State::default();
        let steps = interval(&inner, &mut sub, true)?.ok_or_else(|| format!("nerozumím části «{inner}»"))?;
        let fartlek = label_l.contains("fartlek");
        let rov = steps.iter().any(|s| s.steps.iter().any(|x| x.note.as_deref().is_some_and(|n| n.contains("rovinka"))));
        let gap = steps.iter().any(|s| s.steps.iter().any(|x| x.note.as_deref() == Some(GAP)));
        if gap && fartlek {
            return Err(format!("chybí meziklus: «{inner}»"));
        }
        let steps: Vec<Step> = if fartlek {
            // meziklus ve fartleku je lehký klus v Z2, nikdy zastavení
            steps
                .into_iter()
                .map(|mut r| {
                    for x in r.steps.iter_mut() {
                        if x.kind == Kind::Recovery && x.pace_fast.is_none() && x.note.is_none() {
                            x.note = Some("Z2".into());
                        }
                    }
                    r
                })
                .collect()
        } else {
            steps
        };
        if rov {
            // rovinky až po klidném běhu
            let est: f64 = steps.iter().map(|s| s.est_meters(420.0)).sum();
            let mut run = Step::distance(Kind::Warmup, ((amount * 1000.0 - est) / 100.0).round().max(1.0) * 100.0);
            if label_l.contains("voln") {
                st.free_run = true;
            }
            for n in paren_notes(&main_rest) {
                run = run.note(n);
            }
            st.steps.push(run.note(format!("celkem {total_label}")));
            st.steps.extend(steps);
        } else {
            let filled = if gap { spread_gaps(amount * 1000.0, steps, &total_label)? } else { fill_total(amount * 1000.0, steps, &total_label) };
            st.steps.extend(filled);
            if let Some(first) = st.steps.first_mut() {
                for n in paren_notes(&main_rest) {
                    first.note = Some(match first.note.take() {
                        Some(o) => format!("{o}, {n}"),
                        None => n,
                    });
                }
            }
        }
        return Ok(true);
    }
    let tempo = label_l.contains("tempov") && pace(&main_rest).is_some();
    let kind = if tempo { Kind::Interval } else { Kind::Warmup };
    let mut s = if km { Step::distance(kind, amount * 1000.0) } else { Step::time(kind, amount * 60.0) };
    if main_rest.contains('@') && pace(&main_rest).is_none() {
        return Err(format!("tempo bez čísla: «{seg}»"));
    }
    s = with_pace(s, &main_rest);
    if let Some(n) = range_note(&a, b.as_deref(), &unit, c.name("upto").is_some()) {
        s = s.note(n);
    }
    if label_l.contains("stupňovan") || label_l.contains("stupnovan") {
        s = s.note("stupňovaně");
    }
    for n in paren_notes(&main_rest) {
        s = s.note(n);
    }
    let leftover = PAREN.replace_all(&main_rest, "").trim().trim_end_matches('?').trim().to_string();
    if !leftover.is_empty() && !(leftover.len() <= 3 && leftover.chars().all(|c| !c.is_alphanumeric())) {
        return Err(format!("nerozumím části «{leftover}» v «{seg}»"));
    }
    if label_l.contains("voln") {
        st.free_run = true;
    }
    st.steps.push(s);
    Ok(true)
}

fn segment(seg: &str, st: &mut State) -> R<()> {
    let seg = seg.trim().trim_start_matches(['-', '–']).trim();
    let lower = seg.to_lowercase();
    if st.group.is_some() && !PO_SEG.is_match(seg) && !AFTER_SET.is_match(seg) {
        flush_group(st)?;
    }
    if group(seg, st)? {
        return Ok(());
    }
    // poznámky
    if lower.starts_with("ps:") || lower.starts_with("(ps:") {
        st.notes.push(seg.trim_matches(|c| c == '(' || c == ')').to_string());
        return Ok(());
    }
    if let Some(r) = lower.strip_prefix("rozcvičení:").or_else(|| lower.strip_prefix("rozcviceni:")) {
        let start = seg.len() - r.len();
        st.name.get_or_insert_with(|| "Rozcvičení".into());
        return segment(&seg[start..], st);
    }
    if STRETCH.is_match(seg) {
        let mut what = vec![];
        if lower.starts_with("prot") {
            what.push("protažení".to_string());
        } else if lower.starts_with("abc") {
            let mut t = "ABC".to_string();
            if let Some(m) = Regex::new(r"(\d+)\s*min").unwrap().captures(&lower) {
                t += &format!(" {} min", &m[1]);
            }
            if lower.contains("kopce") {
                t += " do kopce";
            }
            what.push(t);
        } else {
            what.push(seg.trim_end_matches('.').to_string());
        }
        // sloučit s předchozím krokem protažení/ABC
        if let Some(last) = st.steps.last_mut().filter(|l| l.kind == Kind::Other && l.end == End::Lap) {
            last.note = Some(format!("{} a {}", last.note.clone().unwrap_or_default(), what.join(" ")));
        } else {
            st.steps.push(Step::lap(Kind::Other).note(what.join(" ")));
        }
        return Ok(());
    }
    if let Some(c) = WARM_COOL.captures(seg) {
        let kind = if c[1].eq_ignore_ascii_case("R") { Kind::Warmup } else { Kind::Cooldown };
        let a = num(&c[2]);
        let mut s = if c[4].eq_ignore_ascii_case("km") { Step::distance(kind, a * 1000.0) } else { Step::time(kind, a * 60.0) };
        if let Some(n) = range_note(&c[2], c.get(3).map(|m| m.as_str()), &c[4], false) {
            s = s.note(n);
        }
        st.steps.push(s);
        return Ok(());
    }
    if let Some(c) = PO_SEG.captures(seg) {
        let t = pause_secs(&c[1]).ok_or_else(|| format!("neznámá pauza «{seg}»"))?;
        let g = st.group.as_mut().ok_or_else(|| format!("pauza «{seg}» bez složeného opakování"))?;
        if c[2].to_lowercase().starts_with("s") {
            g.series = Some(Step::time(Kind::Rest, t).note("po sérii"));
        } else {
            g.pause_after(len_m(&c[2]), Step::time(Kind::Rest, t))?;
        }
        return Ok(());
    }
    if let Some(c) = AFTER_SET.captures(seg) {
        let step = gap_step(&c[1])?;
        if let Some(g) = st.group.as_mut() {
            g.series = Some(step);
            return Ok(());
        }
        if st.gaps.is_empty() {
            st.steps.push(step);
        } else {
            for &i in &st.gaps {
                st.steps[i] = step.clone();
            }
            st.gaps.clear();
        }
        return Ok(());
    }
    if let Some(c) = PAUSE.captures(seg) {
        let w = c[1].trim().to_lowercase();
        let (t, note) = match w.split_once('-') {
            Some((a, b)) => (secs(&format!("{}min", a.trim())), Some(format!("{}-{} min", a.trim(), b.trim().trim_end_matches("min").trim()))),
            None => (secs(&w), None),
        };
        let t = t.ok_or_else(|| format!("neznámá pauza «{seg}»"))?;
        let mut s = Step::time(Kind::Rest, t);
        if let Some(n) = note {
            s = s.note(n);
        }
        st.steps.push(s);
        return Ok(());
    }
    if REVIEW.is_match(seg) {
        return Err(format!("nejde převést automaticky: «{seg}»"));
    }
    if head(seg, st)? {
        return Ok(());
    }
    if let Some(steps) = interval(seg, st, false)? {
        let base = st.steps.len();
        for (i, s) in steps.iter().enumerate() {
            if s.kind == Kind::Rest && s.note.as_deref() == Some("po sérii") {
                st.gaps.push(base + i);
            }
        }
        st.steps.extend(steps);
        return Ok(());
    }
    if let Some(c) = SINGLE.captures(seg) {
        let rest = c.name("rest").map(|m| m.as_str()).unwrap_or("");
        if pace(rest).is_some() {
            let a = num(&c["a"]);
            let s = if c["unit"].eq_ignore_ascii_case("km") { Step::distance(Kind::Interval, a * 1000.0) } else { Step::time(Kind::Interval, a * 60.0) };
            st.name.get_or_insert_with(|| format!("Tempo {}{}", &c["a"], if c["unit"].eq_ignore_ascii_case("km") { " km" } else { " min" }));
            let mut s = with_pace(s, rest).note("tempo");
            if let Some(n) = range_note(&c["a"], c.name("b").map(|m| m.as_str()), &c["unit"], false) {
                s = s.note(n);
            }
            st.steps.push(s);
            return Ok(());
        }
    }
    if let Some(c) = Regex::new(r"(?i)^(\d+)\s*x\s*(rov\.?|rovinky)$").unwrap().captures(seg) {
        let n: u32 = c[1].parse().unwrap_or(0);
        if !(1..=50).contains(&n) {
            return Err(format!("neplatný počet rovinek: {n}"));
        }
        st.steps.push(Step::repeat(n, vec![Step::distance(Kind::Interval, 100.0).note("rovinka"), Step::lap(Kind::Recovery)]));
        return Ok(());
    }
    if EXTRA.is_match(seg) && !st.steps.is_empty() {
        st.push_note_last(&format!("pak {}", seg.trim_end_matches('.')));
        return Ok(());
    }
    Err(format!("nerozumím části «{seg}»"))
}

/// Každý časový údaj ve tvaru tempa (2:30–11:59) musí být cílem některého kroku.
fn check_paces(text: &str, steps: &[Step]) -> R<()> {
    let mut used = std::collections::HashSet::new();
    fn walk(s: &Step, used: &mut std::collections::HashSet<u32>) {
        used.extend(s.pace_fast);
        used.extend(s.pace_slow);
        for x in &s.steps {
            walk(x, used);
        }
    }
    for s in steps {
        walk(s, &mut used);
    }
    let b = text.as_bytes();
    for m in ANY_TIME.find_iter(text) {
        let before = m.start().checked_sub(1).map(|i| b[i]);
        let after = b.get(m.end()).copied();
        if before.is_some_and(|c| c.is_ascii_digit() || c == b':') || after.is_some_and(|c| c.is_ascii_digit() || c == b':') {
            continue;
        }
        // délka pauzy (`p-2:00`, `pauza 3:00`, `3:00 po sérii`, `1:30 mkl`), ne tempo
        let head = text[..m.start()].to_lowercase();
        let tail = text[m.end()..].trim_start().to_lowercase();
        if ["p-", "pauza", "sérii", "serii"].iter().any(|w| head.trim_end().ends_with(w)) || ["po ", "min", "mkl", "mch"].iter().any(|w| tail.starts_with(w)) {
            continue;
        }
        let c = ANY_TIME.captures(m.as_str()).unwrap();
        let sec = c[1].parse::<u32>().unwrap_or(0) * 60 + c[2].parse::<u32>().unwrap_or(0);
        if (150..720).contains(&sec) && !used.contains(&sec) {
            return Err(format!("tempo {} z plánu není cílem žádného kroku", m.as_str()));
        }
    }
    Ok(())
}

fn check_ranges(steps: &[Step]) -> R<()> {
    for s in steps {
        if let Some(m) = s.meters.filter(|_| s.end == End::Distance) {
            if !(50.0..=60000.0).contains(&m) {
                return Err(format!("vzdálenost mimo rozsah: {m} m"));
            }
        }
        if let Some(t) = s.seconds.filter(|_| s.end == End::Time) {
            if !(5.0..=14400.0).contains(&t) {
                return Err(format!("čas mimo rozsah: {t} s"));
            }
        }
        for p in [s.pace_fast, s.pace_slow].into_iter().flatten() {
            if !(150..=720).contains(&p) {
                return Err(format!("tempo mimo rozsah: {p} s/km"));
            }
        }
        check_ranges(&s.steps)?;
    }
    Ok(())
}

/// Převede zápis jednoho dne. `Err` = ke kontrole, s důvodem česky.
pub fn parse(text: &str) -> R<Parsed> {
    let text = text.trim();
    if text.is_empty() {
        return Err("prázdný plán".into());
    }
    if ALT.is_match(text) {
        return Err("plán nabízí víc možností (lomítko)".into());
    }
    let first = text.lines().next().unwrap_or("");
    if REVIEW.is_match(first) && !first.to_lowercase().starts_with("rozcvi") {
        return Err(format!("nejde převést automaticky: «{}»", first.trim()));
    }
    let mut st = State::default();
    for (i, line) in text.lines().enumerate() {
        // další řádek bez čísla (např. „Fyzioterapie“) je jen poznámka ke dni
        if i > 0 && !line.chars().any(|c| c.is_ascii_digit()) && !line.trim().is_empty() {
            st.notes.push(line.trim().to_string());
            continue;
        }
        for seg in split(line) {
            segment(&seg, &mut st)?;
        }
    }
    flush_group(&mut st)?;
    for &i in &st.gaps {
        st.steps[i] = Step::lap(Kind::Rest).note("pauza po sérii");
    }
    if st.steps.is_empty() {
        return Err("v plánu není žádný běh".into());
    }
    if st.free_run {
        if let Some(s) = st.steps.iter_mut().find(|s| s.kind != Kind::Repeat && s.kind != Kind::Other) {
            let n = s.note.clone().unwrap_or_default();
            if s.pace_fast.is_none() && !Regex::new(r"(?i)\bZ[1-5]\b|\bTF\b").unwrap().is_match(&n) {
                s.note = Some(if n.is_empty() { "Z2".into() } else { format!("Z2, {n}") });
            }
        }
    }
    if st.steps.len() == 1 && st.steps[0].kind == Kind::Warmup {
        st.steps[0].kind = Kind::Interval;
    }
    check_ranges(&st.steps)?;
    check_paces(text, &st.steps)?;
    let w = Workout { name: String::new(), steps: st.steps };
    if w.est_meters() > 60000.0 {
        return Err("celková vzdálenost přesahuje 60 km".into());
    }
    let mut name = st.name.unwrap_or_else(|| "Běh".into());
    if let Some(f) = name.chars().next() {
        name = f.to_uppercase().collect::<String>() + &name[f.len_utf8()..];
    }
    if name.chars().count() > 50 {
        name = name.chars().take(50).collect();
    }
    Ok(Parsed { workout: Workout { name, ..w }, notes: st.notes })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(t: &str) -> Vec<String> {
        parse(t).unwrap_or_else(|e| panic!("{t}: {e}")).workout.lines()
    }

    #[test]
    fn intervaly() {
        assert_eq!(
            lines("R2km, prot., ABC 5min, 2x rov., intervaly: 6x1km (@5:45) s p-2min, V2km"),
            [
                "rozklus 2 km",
                "jiné do Lap (protažení a ABC 5 min)",
                "2×",
                "  úsek 100 m (rovinka)",
                "  meziklus do Lap",
                "6×",
                "  úsek 1 km @5:45",
                "  pauza 2 min",
                "výklus 2 km"
            ]
        );
        assert_eq!(parse("R2km, prot., ABC 5min, 2x rov., intervaly: 6x1km (@5:45) s p-2min, V2km").unwrap().workout.name, "Intervaly 6×1km");
    }

    #[test]
    fn serie_a_rozsahy() {
        let l = lines("R2km, prot., ABC 5min, 2x rov., intervaly: 2x8x400m (@5:30-5:20) s p-1min, po sérii 3min, V2km");
        assert_eq!(&l[5..], ["8×", "  úsek 400 m @5:20–5:30", "  pauza 1 min", "pauza 3 min (po sérii)", "8×", "  úsek 400 m @5:20–5:30", "  pauza 1 min", "výklus 2 km"]);
        let l = lines("R10min, prot., ABC 5min, 2x rov., intervaly: 8-10x800m (@T10 ~ 5:25) s p-1:45, V1-2km");
        assert_eq!(l[0], "rozklus 10 min");
        assert_eq!(&l[5..], ["8× (8-10x)", "  úsek 800 m @5:25", "  pauza 1:45 min", "výklus 1 km (1-2 km)"]);
        let l = lines("Volný běh 10km (do TF 150) + 2x5x100m rov. s p-30s, po sérii 2-3min");
        assert_eq!(l, ["rozklus 10 km (do TF 150)", "5×", "  úsek 100 m (rovinka)", "  pauza 30 s", "pauza 2 min (po sérii 2-3 min)", "5×", "  úsek 100 m (rovinka)", "  pauza 30 s"]);
    }

    #[test]
    fn volne_behy() {
        assert_eq!(lines("Volný běh 10km"), ["úsek 10 km (Z2)"]);
        assert_eq!(lines("Long run 18km (do TF 150)"), ["úsek 18 km (do TF 150)"]);
        assert_eq!(lines("Novoroční long run 20,27km"), ["úsek 20,27 km"]);
        assert_eq!(lines("Volný běh 45-50min (Z2, dýchání nosem)"), ["úsek 45 min (45-50 min, Z2, dýchání nosem)"]);
        assert_eq!(lines("Večerní lehký běh do 10km + 8x100m rov. s mch/mkl"), ["rozklus 10 km (do 10 km)", "8×", "  úsek 100 m (rovinka)", "  meziklus do Lap (chůze/klus)"]);
        assert_eq!(lines("Volný běh 6-8km + posilování"), ["úsek 6 km (Z2, 6-8 km, pak posilování)"]);
        assert_eq!(lines("Ranní běh 6-8km (+ volitelně: 8x100m rov. s mkl)"), ["úsek 6 km (6-8 km, + volitelně: 8x100m rov. s mkl)"]);
        assert_eq!(lines("Volný běh 8-10km\n(PS: Pokud stihneš, jinak ne.)"), ["úsek 8 km (Z2, 8-10 km)"]);
    }

    #[test]
    fn fartlek_a_stridani() {
        assert_eq!(
            lines("Fartlek 10km a v tom 10x2min tempo (@5:30) - 2min mkl"),
            ["rozklus 2 km (Z2 rozklus)", "10×", "  úsek 2 min @5:30", "  meziklus 2 min (Z2)", "výklus 1,5 km (Z2 výklus, dopočteno do 10 km)"]
        );
        assert_eq!(
            lines("Střídavý běh 13km: 1km volně (cca 6:45+) - 1km tempo (5:40-5:35) a takhle střídat 6x a končit volným km "),
            ["6×", "  meziklus 1 km @6:45+ (volně)", "  úsek 1 km @5:35–5:40 (tempo)", "výklus 1 km @6:45+ (volně)"]
        );
        assert_eq!(
            lines("Střídavý běh 70min: 10min volně - 10min tempo (@6:00) - 10min volně - 10min tempo (@6:00) - 10min volně - 10min tempo (@6:00) - 10min volně"),
            ["3×", "  meziklus 10 min (volně)", "  úsek 10 min @6:00 (tempo)", "výklus 10 min (volně)"]
        );
        let l = lines("Tempový long run 20km: 2km volně - 5km tempo (@6:20) - 2km volně - 4km tempo (@6:10) - 2km volně - 3km tempo (@6:00) - 2km volně");
        assert_eq!(l.first().unwrap(), "rozklus 2 km (volně)");
        assert_eq!(l.last().unwrap(), "výklus 2 km (volně)");
        assert_eq!(l.len(), 7);
        assert_eq!(lines("Střídavý běh 7km: 1km volně (cca 7:00) - 1km tempo (cca 6:00) a takhle střídat 3x a končit volným km")[1], "  meziklus 1 km @cca 7:00 (volně)");
    }

    #[test]
    fn long_run_s_useky_bez_meziklusu() {
        let p = parse("Long run 20km a v tom 4x10min lehce tempově (@6:00-5:50)").unwrap();
        assert_eq!(
            p.workout.lines(),
            ["rozklus 2,8 km (Z2 rozklus, klus dopočten do 20 km)", "4×", "  úsek 10 min @5:50–6:00", "  meziklus 2,6 km (Z2 klus)"]
        );
        let total: f64 = p.workout.steps.iter().map(|s| s.est_meters(420.0)).sum();
        assert!((total - 20000.0).abs() < 300.0, "{total}");
        let p = parse("Long run 18km a v tom 3x12min (2km) tempově (@6:00)").unwrap();
        assert_eq!(p.workout.lines()[1..3], ["3×", "  úsek 12 min @6:00"]);
    }

    #[test]
    fn kopce_tempo_pauzy() {
        assert_eq!(
            lines("R3-4km, prot., ABC do kopce, kopce: 10x200m s mkl, V1-2km"),
            ["rozklus 3 km (3-4 km)", "jiné do Lap (protažení a ABC do kopce)", "10×", "  úsek 200 m (do kopce)", "  meziklus do Lap", "výklus 1 km (1-2 km)"]
        );
        assert_eq!(
            lines("R1km, tempový běh 8km (@5:50-5:45), pauza 3-5min, delší rovinky: 8x200m(@5:00-4:50) s p-1min, V1km"),
            ["rozklus 1 km", "úsek 8 km @5:45–5:50", "pauza 3 min (3-5 min)", "8×", "  úsek 200 m @4:50–5:00 (rovinka)", "  pauza 1 min", "výklus 1 km"]
        );
        assert_eq!(lines("R10min, tempově 30min (@6:00), pauza 3min, 6x100m rov. s mkl, V10min")[1], "úsek 30 min @6:00 (tempo)");
        let l = lines("Stupňovaný běh 6km (každý km o cca 10-15s rychleji), prot., ABC 5min, krátké kopce: 10x100mm s mkl, po sérii mch, V2km");
        assert_eq!(l[0], "rozklus 6 km (stupňovaně, každý km o cca 10-15s rychleji)");
        assert_eq!(l[5], "pauza do Lap (chůze po sérii)");
        assert_eq!(lines("Fartlek 12-14km a v tom 15x1:30 @5:30-5:25 s 1:30 mkl")[2], "  úsek 1:30 min @5:25–5:30");
    }

    #[test]
    fn slozena_opakovani() {
        let l = lines("R2km, intervaly: 3x(1000m @5:30 - 600m @5:25 - 200m @5:20) s p-2min po 1000m, 1:30 po 600, 3min po sérii, V2km");
        assert_eq!(&l[1..9], ["3×", "  úsek 1 km @5:30", "  pauza 2 min", "  úsek 600 m @5:25", "  pauza 1:30 min", "  úsek 200 m @5:20", "  pauza 3 min (po sérii)", "výklus 2 km"]);
        let l = lines("R2km, intervaly: 4x(1200 @Thalf ~5:40-5:35 - 800 @T10 ~ 5:30), pauza 1:30 po 1200, po sérii 2:30, V2km");
        assert_eq!(&l[1..6], ["4×", "  úsek 1,2 km @5:35–5:40", "  pauza 1:30 min", "  úsek 800 m @5:30", "  pauza 2:30 min (po sérii)"]);
        let l = lines("R2km, intervaly: 5x5min (4min @5:25 + 1min @5:10) s p-2min, V2km");
        assert_eq!(&l[1..5], ["5×", "  úsek 4 min @5:25", "  úsek 1 min @5:10", "  pauza 2 min"]);
        let l = lines("R10min, intervaly: 4x1600m rozloženě: 800m @5:40 - 600m @6:00 - 200m @5:25 s p-2min, V10min");
        assert_eq!(&l[1..6], ["4×", "  úsek 800 m @5:40", "  úsek 600 m @6:00", "  úsek 200 m @5:25", "  pauza 2 min"]);
        assert!(parse("R2km, intervaly: 3x(1000m @5:30 - 600m @5:25), V2km").is_err(), "bez pauzy");
        // další řádek bez čísla je poznámka, ne krok
        let p = parse("Volný běh 8km\nFyzioterapie").unwrap();
        assert_eq!(p.notes, ["Fyzioterapie"]);
    }

    #[test]
    fn ke_kontrole() {
        for t in [
            "Osobní trénink (video, ABC)",
            "Zátěžový test (místo tréninku)",
            "Var 1: Volný běh 8km + 8x100m rov. s mch\nVar 2: Veslo 30-40min",
            "Rege běh 6-8km / cyklistika / volno",
            "Birell GP 10km",
            "VOLNO",
            "Fartlek 8km a v tom 6x2min tempo (@5:30)",
            "Long run 5km a v tom 4x10min tempově (@6:00)",
            "Test Laktátového prahu 7:30 h",
            "R2km, intervaly: 8x800m (@T10) s p-2min, V2km",
        ] {
            assert!(parse(t).is_err(), "{t} → {:?}", parse(t).map(|p| p.workout.lines()));
        }
    }
}

/// Kontrola na vlastních zápisech mimo git: `PLAN_TEXTS=soubor cargo test -p runlab-mod-plan-parser zapisy -- --ignored --nocapture`
/// (jeden zápis na řádek, `¶` = nový řádek v buňce).
#[cfg(test)]
#[test]
#[ignore]
fn zapisy() {
    let Ok(path) = std::env::var("PLAN_TEXTS") else { return };
    let (mut ok, mut bad) = (0, 0);
    for t in std::fs::read_to_string(path).unwrap().lines().filter(|l| !l.trim().is_empty()) {
        let t = t.replace('¶', "\n");
        match parse(&t) {
            Ok(p) => {
                ok += 1;
                println!("OK  {t}\n    = {} | {}", p.workout.name, p.workout.lines().join(" · "));
            }
            Err(e) => {
                bad += 1;
                println!("KON {t}\n    ! {e}");
            }
        }
    }
    println!("převedeno {ok}, ke kontrole {bad}");
}
