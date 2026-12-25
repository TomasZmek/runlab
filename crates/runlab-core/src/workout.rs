//! Strukturovaný trénink (#29): kroky s délkou a cílem tempa, společný formát pro převodník plánu
//! (modul `plan-parser`, později `plan-ai`) a odeslání do hodinek (modul `garmin-bridge`).
//! Ukládá se jako JSON do tabulky `workouts` (`steps_json`).
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Warmup,
    Interval,
    Recovery,
    Rest,
    Cooldown,
    Other,
    Repeat,
}

/// Čím krok končí: vzdálenost, čas, stisk tlačítka Lap, nebo (u opakování) počet opakování.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum End {
    Distance,
    Time,
    Lap,
    Iterations,
}

/// Přibližné tempo: `plus` = „6:45+“ (nejrychleji 6:45, pomaleji podle pocitu),
/// `about` = „cca 7:00“ (ne rychleji, nanejvýš mírně pomaleji).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Approx {
    Plus,
    About,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Step {
    pub kind: Kind,
    pub end: End,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meters: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
    /// Rychlejší hranice tempa v s/km.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pace_fast: Option<u32>,
    /// Pomalejší hranice tempa v s/km.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pace_slow: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pace_approx: Option<Approx>,
    /// Poznámka do hodinek, např. „TF do 150“, „Z2“, „do kopce“, „8-10 km“.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeats: Option<u32>,
    /// Kroky opakování (jen u `Kind::Repeat`, opakování v opakování není).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
}

impl Step {
    pub fn new(kind: Kind, end: End) -> Self {
        Step { kind, end, meters: None, seconds: None, pace_fast: None, pace_slow: None, pace_approx: None, note: None, repeats: None, steps: vec![] }
    }
    pub fn distance(kind: Kind, meters: f64) -> Self {
        Step { meters: Some(meters), ..Step::new(kind, End::Distance) }
    }
    pub fn time(kind: Kind, seconds: f64) -> Self {
        Step { seconds: Some(seconds), ..Step::new(kind, End::Time) }
    }
    pub fn lap(kind: Kind) -> Self {
        Step::new(kind, End::Lap)
    }
    pub fn repeat(n: u32, steps: Vec<Step>) -> Self {
        Step { repeats: Some(n), steps, ..Step::new(Kind::Repeat, End::Iterations) }
    }
    pub fn note(mut self, note: impl Into<String>) -> Self {
        let n = note.into();
        let n = n.trim();
        if !n.is_empty() {
            self.note = Some(match self.note.take() {
                Some(old) if !old.is_empty() => format!("{old}, {n}"),
                _ => n.to_string(),
            });
        }
        self
    }
    pub fn pace(mut self, fast: u32, slow: u32, approx: Option<Approx>) -> Self {
        self.pace_fast = Some(fast.min(slow));
        self.pace_slow = Some(fast.max(slow));
        self.pace_approx = approx;
        self
    }

    /// Odhad vzdálenosti v metrech (časové kroky podle tempa, jinak podle `easy` s/km; Lap = 0).
    pub fn est_meters(&self, easy: f64) -> f64 {
        match self.end {
            End::Iterations => self.repeats.unwrap_or(0) as f64 * self.steps.iter().map(|s| s.est_meters(easy)).sum::<f64>(),
            End::Distance => self.meters.unwrap_or(0.0),
            End::Time => {
                let p = match (self.pace_fast, self.pace_slow) {
                    (Some(a), Some(b)) => (a + b) as f64 / 2.0,
                    (Some(a), None) | (None, Some(a)) => a as f64,
                    _ => easy,
                };
                self.seconds.unwrap_or(0.0) * 1000.0 / p
            }
            End::Lap => 0.0,
        }
    }

    /// Odhad trvání v sekundách (kroky na vzdálenost podle tempa, jinak podle `easy` s/km; Lap = 0).
    pub fn est_seconds(&self, easy: f64) -> f64 {
        match self.end {
            End::Iterations => self.repeats.unwrap_or(0) as f64 * self.steps.iter().map(|s| s.est_seconds(easy)).sum::<f64>(),
            End::Time => self.seconds.unwrap_or(0.0),
            End::Distance => {
                let p = match (self.pace_fast, self.pace_slow) {
                    (Some(a), Some(b)) => (a + b) as f64 / 2.0,
                    (Some(a), None) | (None, Some(a)) => a as f64,
                    _ => easy,
                };
                self.meters.unwrap_or(0.0) * p / 1000.0
            }
            End::Lap => 0.0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Workout {
    pub name: String,
    pub steps: Vec<Step>,
}

/// `m:ss` z sekund (tempo na km).
pub fn fmt_pace(s: u32) -> String {
    format!("{}:{:02}", s / 60, s % 60)
}

fn fmt_dist(m: f64) -> String {
    if m >= 1000.0 {
        let km = m / 1000.0;
        let t = format!("{km:.2}");
        format!("{} km", t.trim_end_matches('0').trim_end_matches('.').replace('.', ","))
    } else {
        format!("{m:.0} m")
    }
}

fn fmt_time(s: f64) -> String {
    let s = s.round() as u64;
    if s >= 60 {
        if s.is_multiple_of(60) {
            format!("{} min", s / 60)
        } else {
            format!("{}:{:02} min", s / 60, s % 60)
        }
    } else {
        format!("{s} s")
    }
}

fn kind_label(k: Kind) -> &'static str {
    match k {
        Kind::Warmup => "rozklus",
        Kind::Interval => "úsek",
        Kind::Recovery => "meziklus",
        Kind::Rest => "pauza",
        Kind::Cooldown => "výklus",
        Kind::Other => "jiné",
        Kind::Repeat => "opakuj",
    }
}

fn step_line(s: &Step) -> String {
    let mut t = kind_label(s.kind).to_string();
    match s.end {
        End::Distance => t += &format!(" {}", fmt_dist(s.meters.unwrap_or(0.0))),
        End::Time => t += &format!(" {}", fmt_time(s.seconds.unwrap_or(0.0))),
        End::Lap => t += " do Lap",
        End::Iterations => {}
    }
    if let (Some(f), Some(w)) = (s.pace_fast, s.pace_slow) {
        t += &match s.pace_approx {
            Some(Approx::Plus) => format!(" @{}+", fmt_pace(f)),
            Some(Approx::About) => format!(" @cca {}", fmt_pace(f)),
            None if f == w => format!(" @{}", fmt_pace(f)),
            None => format!(" @{}–{}", fmt_pace(f), fmt_pace(w)),
        };
    }
    if let Some(n) = &s.note {
        t += &format!(" ({n})");
    }
    t
}

impl Workout {
    /// Náhled po řádcích (opakování odsazené), např. pro kalendář.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![];
        for s in &self.steps {
            if s.kind == Kind::Repeat {
                out.push(format!("{}×{}", s.repeats.unwrap_or(0), s.note.as_ref().map(|n| format!(" ({n})")).unwrap_or_default()));
                out.extend(s.steps.iter().map(|x| format!("  {}", step_line(x))));
            } else {
                out.push(step_line(s));
            }
        }
        out
    }

    /// Odhad naběhané vzdálenosti (časové kroky bez tempa po 6:00/km, pauzy se nepočítají).
    pub fn est_meters(&self) -> f64 {
        self.est_meters_at(360.0)
    }

    /// Odhad naběhané vzdálenosti s volným tempem `easy` s/km (#33); pauzy se nepočítají.
    pub fn est_meters_at(&self, easy: f64) -> f64 {
        fn run(s: &Step, easy: f64) -> f64 {
            match s.kind {
                Kind::Rest => 0.0,
                Kind::Repeat => s.repeats.unwrap_or(0) as f64 * s.steps.iter().map(|x| run(x, easy)).sum::<f64>(),
                _ => s.est_meters(easy),
            }
        }
        self.steps.iter().map(|s| run(s, easy)).sum()
    }

    /// Odhad trvání v sekundách s volným tempem `easy` s/km (#33), včetně pauz.
    pub fn est_seconds(&self, easy: f64) -> f64 {
        self.steps.iter().map(|s| s.est_seconds(easy)).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nahled_a_json() {
        let w = Workout {
            name: "Intervaly 6×1 km".into(),
            steps: vec![
                Step::distance(Kind::Warmup, 2000.0),
                Step::lap(Kind::Other).note("protažení a ABC 5 min"),
                Step::repeat(6, vec![Step::distance(Kind::Interval, 1000.0).pace(345, 345, None), Step::time(Kind::Rest, 120.0)]),
                Step::distance(Kind::Cooldown, 1500.0).pace(405, 405, Some(Approx::Plus)),
            ],
        };
        assert_eq!(
            w.lines(),
            ["rozklus 2 km", "jiné do Lap (protažení a ABC 5 min)", "6×", "  úsek 1 km @5:45", "  pauza 2 min", "výklus 1,5 km @6:45+"]
        );
        let j = serde_json::to_string(&w.steps[2]).unwrap();
        assert!(j.contains(r#""kind":"repeat""#) && !j.contains("meters\":null"), "{j}");
        let back: Workout = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
        assert_eq!(back, w);
        assert_eq!(w.est_meters(), 2000.0 + 6000.0 + 1500.0, "pauzy se nepočítají");
        assert_eq!(w.est_seconds(300.0), 600.0 + 6.0 * (345.0 + 120.0) + 607.5, "rozklus volným tempem, úseky tempem úseku, pauzy v čase");
        let free = Workout { name: "Volný běh 60 min".into(), steps: vec![Step::time(Kind::Other, 3600.0)] };
        assert_eq!((free.est_meters_at(400.0), free.est_seconds(400.0)), (9000.0, 3600.0));
        // jednotlivý krok počítá i pauzu jako klus (doplnění fartleku stejně jako v n8n)
        assert_eq!(w.steps[2].est_meters(360.0), 6.0 * (1000.0 + 120.0 * 1000.0 / 360.0));
        assert_eq!(Step::time(Kind::Interval, 300.0).pace(300, 300, None).est_meters(360.0), 1000.0);
    }
}
