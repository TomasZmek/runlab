//! Volné tempo pro odhady (#33): z tempa a tepu podobných běhů za posledních 8 týdnů.

use crate::{runtime::Runtime, schema::ACTIVITIES, web::{col_f64, col_str}, zones::Timeline};
use chrono::{Duration, NaiveDate};
use serde::Serialize;

/// Tempo bez dat (s/km).
pub const DEFAULT: f64 = 360.0;
const DAYS: i64 = 56;
const MIN_RUNS: usize = 3;
const RUN_TYPES: &[&str] = &["running", "trail_running", "treadmill_running", "track_running"];

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct EasyPace {
    /// s/km
    pub sec_per_km: f64,
    /// Z kolika běhů.
    pub runs: usize,
    /// Popis původu, např. „medián 5 lehkých běhů (tep do 145) za 8 týdnů“.
    pub source: String,
}

impl EasyPace {
    pub fn fallback() -> Self {
        EasyPace { sec_per_km: DEFAULT, runs: 0, source: "bez dat z běhů, 6:00/km".into() }
    }
}

/// Běh: vzdálenost (m), čas (s), průměrný tep.
pub type Run = (f64, f64, Option<f64>);

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// Volné tempo z běhů: medián běhů s tepem do `hr_max` (horní hranice Z2); když jich je málo,
/// medián pomalejší poloviny všech běhů. `None`, když je běhů málo.
pub fn from_runs(runs: &[Run], hr_max: Option<f64>) -> Option<EasyPace> {
    let ok: Vec<(f64, Option<f64>)> = runs
        .iter()
        .filter(|(d, t, _)| *d >= 3000.0 && *t > 0.0)
        .map(|(d, t, hr)| (t / (d / 1000.0), *hr))
        .filter(|(p, _)| (180.0..=900.0).contains(p))
        .collect();
    if let Some(m) = hr_max {
        let easy: Vec<f64> = ok.iter().filter(|(_, hr)| hr.is_some_and(|h| h > 0.0 && h <= m)).map(|(p, _)| *p).collect();
        if easy.len() >= MIN_RUNS {
            let n = easy.len();
            return Some(EasyPace { sec_per_km: median(easy).round(), runs: n, source: format!("medián {n} lehkých běhů (tep do {m:.0}) za 8 týdnů") });
        }
    }
    if ok.len() < MIN_RUNS {
        return None;
    }
    let mut all: Vec<f64> = ok.iter().map(|(p, _)| *p).collect();
    all.sort_by(f64::total_cmp);
    let slow = all.split_off(all.len() / 2);
    let n = ok.len();
    Some(EasyPace { sec_per_km: median(slow).round(), runs: n, source: format!("pomalejší polovina {n} běhů za 8 týdnů") })
}

/// Volné tempo k danému dni z uložených aktivit; bez dat 6:00/km.
pub fn estimate(rt: &Runtime, today: NaiveDate) -> EasyPace {
    load(rt, today).unwrap_or_else(EasyPace::fallback)
}

fn load(rt: &Runtime, today: NaiveDate) -> Option<EasyPace> {
    let df = rt.store.read(&ACTIVITIES).ok()??;
    let (from, to) = ((today - Duration::days(DAYS)).to_string(), today.to_string());
    let (date, ty) = (col_str(&df, "date"), col_str(&df, "type"));
    let (dist, dur, hr) = (col_f64(&df, "distance_m"), col_f64(&df, "duration_s"), col_f64(&df, "avg_hr"));
    let runs: Vec<Run> = (0..df.height())
        .filter(|i| RUN_TYPES.contains(&ty[*i].as_str()))
        .filter(|i| date[*i].get(..10).is_some_and(|d| d >= from.as_str() && d <= to.as_str()))
        .filter_map(|i| Some((dist[i]?, dur[i]?, hr[i])))
        .collect();
    let band = Timeline::load(rt).aerobic(&to);
    from_runs(&runs, Some(band.hi))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volne_tempo() {
        // 10 km za 60 min = 6:00/km, tep 140
        let easy = vec![(10000.0, 3600.0, Some(140.0)), (8000.0, 2960.0, Some(138.0)), (12000.0, 4440.0, Some(142.0)), (5000.0, 1500.0, Some(170.0))];
        let p = from_runs(&easy, Some(145.0)).unwrap();
        assert_eq!((p.sec_per_km, p.runs), (370.0, 3), "{}", p.source);
        // bez tepu: pomalejší polovina
        let no_hr: Vec<Run> = [300.0, 320.0, 360.0, 400.0].iter().map(|p| (10000.0, p * 10.0, None)).collect();
        assert_eq!(from_runs(&no_hr, Some(145.0)).unwrap().sec_per_km, 380.0);
        // málo běhů, krátké a nesmyslné se nepočítají
        assert!(from_runs(&[(2000.0, 600.0, None), (10000.0, 0.0, None), (10000.0, 100.0, None)], None).is_none());
    }

    #[test]
    fn z_ulozenych_aktivit() {
        use crate::store::{tests::TempDir, Store};
        use polars::prelude::*;
        let dir = TempDir::new("easy-pace");
        let rt = Runtime::new(Store::open(&dir.0).unwrap(), vec![]).unwrap();
        let today: NaiveDate = "2027-03-01".parse().unwrap();
        assert_eq!(estimate(&rt, today), EasyPace::fallback());
        let df = df!(
            "id" => ["a", "b", "c", "d", "e"], "athlete_id" => [1i64; 5], "source" => ["manual"; 5],
            "date" => ["2027-02-25", "2027-02-20", "2027-02-10", "2026-12-01", "2027-02-27"],
            "type" => ["running", "running", "trail_running", "running", "cycling"],
            "distance_m" => [10000.0, 10000.0, 10000.0, 10000.0, 30000.0],
            "duration_s" => [3900.0, 4000.0, 4100.0, 3000.0, 3600.0],
            "avg_hr" => [None::<f64>, None, None, None, None]
        )
        .unwrap();
        rt.store.upsert(&ACTIVITIES, df).unwrap();
        let p = estimate(&rt, today);
        assert_eq!((p.sec_per_km, p.runs), (405.0, 3), "starý běh a kolo se nepočítají: {}", p.source);
    }
}
