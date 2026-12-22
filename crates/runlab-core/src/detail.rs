//! Detail aktivity (#17): souhrn, kola, grafy tempa, tepu a výšky a čas v tepových zónách.
//! Vše z kanonických dat (`activities`, `activity_laps`, `activity_streams/{id}`), takže funguje
//! pro každý zdroj, který je dodá.
use crate::{
    manual::ACTIVITY_TYPES,
    runtime::Runtime,
    schema::{ACTIVITIES, ACTIVITY_LAPS, PROFILE},
    web::{col_f64, col_str, esc, hms, num, pace},
};
use anyhow::Result;
use axum::{
    extract::{Path as UrlPath, State},
    http::StatusCode,
    response::{Html, IntoResponse, Response},
    routing::get,
    Router,
};
use polars::prelude::*;
use std::sync::Arc;

pub fn router(rt: Arc<Runtime>) -> Router {
    Router::new().route("/aktivity/{id}", get(detail_page)).with_state(rt)
}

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

/// Spojnicový graf jako SVG, osa x ve metrech (popisek vpravo dole v km). `invert` = menší hodnota nahoře (tempo).
pub fn line_svg(x: &[f64], y: &[Option<f64>], title: &str, fmt: impl Fn(f64) -> String, invert: bool) -> String {
    let end = x.iter().zip(y).rev().find(|(_, v)| v.is_some()).map(|(a, _)| *a).unwrap_or(0.0);
    line_svg_axis(x, y, title, fmt, invert, &format!("{:.1} km", end / 1000.0))
}

/// Spojnicový graf s vlastním popiskem konce osy x (např. datum posledního bodu).
pub fn line_svg_axis(x: &[f64], y: &[Option<f64>], title: &str, fmt: impl Fn(f64) -> String, invert: bool, x_label: &str) -> String {
    let pts: Vec<(f64, f64)> = x.iter().zip(y).filter_map(|(a, b)| b.map(|b| (*a, b))).collect();
    if pts.len() < 2 {
        return String::new();
    }
    // zúžení na ~600 bodů
    let step = (pts.len() / 600).max(1);
    let pts: Vec<(f64, f64)> = pts.iter().step_by(step).copied().collect();
    let (x0, x1) = (pts[0].0, pts[pts.len() - 1].0);
    let (mut lo, mut hi) = pts.iter().fold((f64::MAX, f64::MIN), |(l, h), p| (l.min(p.1), h.max(p.1)));
    if hi - lo < 1e-9 {
        lo -= 1.0;
        hi += 1.0;
    }
    let (w, h) = (800.0, 140.0);
    let sx = |v: f64| (v - x0) / (x1 - x0).max(1e-9) * w;
    let sy = |v: f64| {
        let r = (v - lo) / (hi - lo);
        if invert {
            r * h
        } else {
            h - r * h
        }
    };
    let line: String = pts.iter().map(|(a, b)| format!("{:.1},{:.1} ", sx(*a), sy(*b))).collect();
    let (top, bottom) = if invert { (lo, hi) } else { (hi, lo) };
    format!(
        "<h3>{}</h3><svg viewBox=\"-60 -10 {} {}\" width=\"100%\" role=\"img\" aria-label=\"{}\">\
         <polyline points=\"{line}\" fill=\"none\" stroke=\"#2a6\" stroke-width=\"1.5\"/>\
         <line x1=\"0\" y1=\"{h}\" x2=\"{w}\" y2=\"{h}\" stroke=\"#ccc\"/>\
         <text x=\"-6\" y=\"8\" font-size=\"12\" text-anchor=\"end\">{}</text>\
         <text x=\"-6\" y=\"{h}\" font-size=\"12\" text-anchor=\"end\">{}</text>\
         <text x=\"{w}\" y=\"{}\" font-size=\"12\" text-anchor=\"end\" fill=\"#888\">{}</text></svg>",
        esc(title),
        w + 70.0,
        h + 30.0,
        esc(title),
        esc(&fmt(top)),
        esc(&fmt(bottom)),
        h + 18.0,
        esc(x_label)
    )
}

fn render(rt: &Runtime, id: &str) -> Result<Option<Html<String>>> {
    let Some(all) = rt.store.read(&ACTIVITIES)? else { return Ok(None) };
    let a = all.lazy().filter(col("id").eq(lit(id))).collect()?;
    if a.height() == 0 {
        return Ok(None);
    }
    let s = |k: &str| col_str(&a, k).into_iter().next().unwrap_or_default();
    let v = |k: &str| col_f64(&a, k).first().copied().flatten();
    let typ = s("type");
    let typ_label = ACTIVITY_TYPES.iter().find(|(k, _)| *k == typ).map(|(_, l)| l.to_string()).unwrap_or(typ);
    let mut b = format!(
        "<h2>{}</h2><p class=\"mut\">{} · {} · zdroj {}</p>\
         <table><tr><th>km</th><th>čas</th><th>tempo</th><th>prům. tep</th><th>max. tep</th><th>↑ m</th><th>kcal</th><th>aerobní TE</th></tr>\
         <tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr></table>",
        esc(&s("name")),
        esc(s("start").get(..16).unwrap_or(&s("start"))),
        esc(&typ_label),
        esc(&s("source")),
        num(v("distance_m").map(|d| d / 1000.0), 2),
        hms(v("duration_s")),
        pace(v("avg_speed")),
        num(v("avg_hr"), 0),
        num(v("max_hr"), 0),
        num(v("elevation_m"), 0),
        num(v("kcal"), 0),
        num(v("aerobic_te"), 1),
    );

    // panely modulů (mapa trasy apod.)
    for w in rt.activity_panels(id) {
        b += &format!("<h3>{}</h3>{}", esc(&w.title), w.html);
    }

    // kola
    if let Some(laps) = rt.store.read(&ACTIVITY_LAPS)? {
        let laps = laps.lazy().filter(col("activity_id").eq(lit(id))).sort(["lap"], Default::default()).collect()?;
        if laps.height() > 0 {
            let (n, dist, dur, spd, hr, mx, el) = (
                col_f64(&laps, "lap"),
                col_f64(&laps, "distance_m"),
                col_f64(&laps, "duration_s"),
                col_f64(&laps, "avg_speed"),
                col_f64(&laps, "avg_hr"),
                col_f64(&laps, "max_hr"),
                col_f64(&laps, "elevation_m"),
            );
            b += "<h3>Kola</h3><table><tr><th>#</th><th>km</th><th>čas</th><th>tempo</th><th>prům. tep</th><th>max. tep</th><th>↑ m</th></tr>";
            for i in 0..laps.height() {
                b += &format!(
                    "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                    num(n[i], 0),
                    num(dist[i].map(|d| d / 1000.0), 2),
                    hms(dur[i]),
                    pace(spd[i]),
                    num(hr[i], 0),
                    num(mx[i], 0),
                    num(el[i], 0)
                );
            }
            b += "</table>";
        }
    }

    // časová řada: zóny a grafy
    match rt.store.read_stream(id)? {
        Some(st) if st.height() > 1 => {
            let st = st.lazy().sort(["t"], Default::default()).collect()?;
            let (t, hr, spd, ele, dist) =
                (col_f64(&st, "t"), col_f64(&st, "hr"), col_f64(&st, "speed"), col_f64(&st, "elevation"), col_f64(&st, "distance_m"));
            let (hr_max, from) = max_hr(rt);
            if hr.iter().any(Option::is_some) {
                let z = zone_seconds(&t, &hr, hr_max);
                let total: f64 = z.iter().sum::<f64>().max(1.0);
                b += &format!(
                    "<h3>Čas v tepových zónách</h3><p class=\"mut\">Maximální tep {hr_max:.0} ({from}), zóny po 10 % od 50 %.</p>\
                     <table><tr><th class=\"l\">Zóna</th><th>tep</th><th>čas</th><th class=\"l\">podíl</th></tr>"
                );
                for (i, secs) in z.iter().enumerate() {
                    let (lo, hi) = ZONES[i];
                    let share = secs / total * 100.0;
                    b += &format!(
                        "<tr><td class=\"l\">Z{}</td><td>{:.0}–{}</td><td>{}</td><td class=\"l\">\
                         <span style=\"display:inline-block;height:.8rem;width:{:.0}%;background:#2a6;vertical-align:middle\"></span> {:.0} %</td></tr>",
                        i + 1,
                        lo * hr_max,
                        if hi > 1.0 { "max".to_string() } else { format!("{:.0}", hi * hr_max) },
                        hms(Some(*secs)),
                        share,
                        share
                    );
                }
                b += "</table>";
            }
            // osa x: vzdálenost, jinak čas
            let x: Vec<f64> = if dist.iter().any(Option::is_some) {
                let mut last = 0.0;
                dist.iter().map(|d| { last = d.unwrap_or(last); last }).collect()
            } else {
                t.iter().map(|v| v.unwrap_or(0.0)).collect()
            };
            // tempo jen pro rozumné rychlosti (2:30–15:00 min/km), ať stání nerozbije osu
            // a vyhlazené přes 30 s, GPS tempo je jinak nečitelné
            let pace_s: Vec<Option<f64>> = spd.iter().map(|v| v.filter(|s| (1.1..=6.7).contains(s)).map(|s| 1000.0 / s)).collect();
            b += &line_svg(&x, &smooth(&t, &pace_s, 30.0), "Tempo (min/km, průměr 30 s)", |p| hms(Some(p)), true);
            b += &line_svg(&x, &hr, "Tep", |v| format!("{v:.0}"), false);
            b += &line_svg(&x, &ele, "Výška (m n. m.)", |v| format!("{v:.0}"), false);
        }
        Some(_) => b += "<p class=\"mut\">Zdroj k této aktivitě časovou řadu nedodal.</p>",
        None => b += "<p class=\"mut\">Kola a grafy se ještě nestáhly (modul je doplňuje postupně).</p>",
    }
    b += "<p><a href=\"/activities\">← Aktivity</a> · <a href=\"/kalendar\">Kalendář</a></p>";
    Ok(Some(rt.page("Aktivita", b)))
}

async fn detail_page(State(rt): State<Arc<Runtime>>, UrlPath(id): UrlPath<String>) -> Response {
    match render(&rt, &id) {
        Ok(Some(h)) => h.into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, rt.page("Aktivita", "<p>Aktivita neexistuje.</p>".into())).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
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
    fn graf() {
        let svg = line_svg(&[0.0, 1000.0, 2000.0], &[Some(300.0), None, Some(280.0)], "Tempo", |p| hms(Some(p)), true);
        assert!(svg.contains("<polyline") && svg.contains("4:40") && svg.contains("5:00"));
        assert!(svg.contains(">2.0 km<"));
        let svg = line_svg_axis(&[0.0, 1.0], &[Some(1.0), Some(2.0)], "HRV", |v| v.to_string(), false, "1. 12. – 22. 12.");
        assert!(svg.contains(">1. 12. – 22. 12.<") && !svg.contains(" km<"));
        assert!(line_svg(&[0.0], &[Some(1.0)], "x", |v| v.to_string(), false).is_empty());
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
