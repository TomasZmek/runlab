//! Výpočty pro detail aktivity (#17): maximální tep, čas v tepových zónách a vyhlazení časových řad.
//! Vše z kanonických dat, takže funguje pro každý zdroj, který je dodá; data vrací `activity_api`.
use crate::{
    runtime::Runtime,
    schema::{ACTIVITIES, PROFILE},
    web::{col_f64, col_str},
};
use polars::prelude::*;

/// Hranice zón v % maximální tepovky (Z1 50–60 … Z5 90–100).
pub const ZONES: [(f64, f64); 5] = [(0.5, 0.6), (0.6, 0.7), (0.7, 0.8), (0.8, 0.9), (0.9, 10.0)];

/// Maximální tep pro zóny: profil (`max_hr`, nejnovější platný), jinak nejvyšší naměřený, jinak 190.
pub fn max_hr(rt: &Runtime) -> (f64, &'static str) {
    if let Ok(Some(df)) = rt.store.read(&PROFILE) {
        if let Ok(df) = df.lazy().filter(col("key").eq(lit("max_hr"))).sort(["valid_from"], Default::default()).collect() {
            if let Some(v) = col_str(&df, "value_json").last().and_then(|s| s.trim().parse::<f64>().ok()).filter(|v| *v > 100.0) {
                return (v, "z profilu");
            }
        }
    }
    let measured = rt
        .store
        .read(&ACTIVITIES)
        .ok()
        .flatten()
        .map(|df| col_f64(&df, "max_hr").into_iter().flatten().filter(|v| *v < 230.0).fold(0.0, f64::max))
        .unwrap_or(0.0);
    if measured > 100.0 {
        (measured, "nejvyšší naměřený")
    } else {
        (190.0, "výchozí odhad")
    }
}

/// Sekundy v jednotlivých zónách z časové řady (`t`, `hr`); vzorek trvá do dalšího (max 30 s).
pub fn zone_seconds(t: &[Option<f64>], hr: &[Option<f64>], hr_max: f64) -> [f64; 5] {
    let mut out = [0.0; 5];
    for i in 0..t.len().saturating_sub(1) {
        let (Some(a), Some(b), Some(h)) = (t[i], t[i + 1], hr.get(i).copied().flatten()) else { continue };
        let dt = (b - a).clamp(0.0, 30.0);
        let p = h / hr_max;
        if let Some(z) = ZONES.iter().position(|(lo, hi)| p >= *lo && p < *hi) {
            out[z] += dt;
        }
    }
    out
}

/// Klouzavý průměr přes okno `secs` sekund (podle `t`); chybějící hodnoty se přeskočí.
pub fn smooth(t: &[Option<f64>], y: &[Option<f64>], secs: f64) -> Vec<Option<f64>> {
    let (mut lo, mut sum, mut n) = (0usize, 0.0, 0usize);
    let mut out = Vec::with_capacity(y.len());
    for i in 0..y.len() {
        if let Some(v) = y[i] {
            sum += v;
            n += 1;
        }
        let ti = t.get(i).copied().flatten().unwrap_or(0.0);
        while lo < i && ti - t.get(lo).copied().flatten().unwrap_or(ti) > secs {
            if let Some(v) = y[lo] {
                sum -= v;
                n -= 1;
            }
            lo += 1;
        }
        out.push(y[i].and(if n > 0 { Some(sum / n as f64) } else { None }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        schema::ACTIVITY_STREAMS,
        store::{tests::TempDir, Store},
    };

    #[test]
    fn zony() {
        let t: Vec<Option<f64>> = (0..5).map(|i| Some(i as f64 * 10.0)).collect();
        let hr = vec![Some(100.0), Some(130.0), Some(150.0), Some(185.0), Some(190.0)];
        let z = zone_seconds(&t, &hr, 200.0);
        assert_eq!(z, [10.0, 10.0, 10.0, 0.0, 10.0]);
        // díra v datech se počítá nejvýš 30 s
        let z = zone_seconds(&[Some(0.0), Some(600.0)], &[Some(150.0), None], 200.0);
        assert_eq!(z[2], 30.0);
    }

    #[test]
    fn vyhlazeni() {
        let t: Vec<Option<f64>> = (0..5).map(|i| Some(i as f64 * 10.0)).collect();
        let y = vec![Some(10.0), Some(20.0), None, Some(30.0), Some(40.0)];
        let s = smooth(&t, &y, 15.0);
        assert_eq!(s, vec![Some(10.0), Some(15.0), None, Some(30.0), Some(35.0)]);
    }

    #[test]
    fn casova_rada_v_souboru() {
        let dir = TempDir::new("stream");
        let store = Store::open(&dir.0).unwrap();
        let df = df!("athlete_id" => [1i64, 1], "activity_id" => ["garmin-bridge:7", "garmin-bridge:7"], "t" => [0.0, 5.0], "hr" => [120.0, 125.0]).unwrap();
        store.write_stream("garmin-bridge:7", df.clone()).unwrap();
        assert!(store.stream_path("garmin-bridge:7").ends_with("activity_streams/garmin-bridge_7.parquet"));
        assert!(store.stream_path("../x").ends_with("activity_streams/___x.parquet"));
        let back = store.read_stream("garmin-bridge:7").unwrap().unwrap();
        assert_eq!(back.width(), ACTIVITY_STREAMS.columns.len());
        assert_eq!(col_f64(&back, "hr"), vec![Some(120.0), Some(125.0)]);
        assert!(store.write_stream("jina", df).is_err(), "řada jiné aktivity");
    }
}
