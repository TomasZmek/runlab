//! Web shell jádra: layout stránky, escapování a formátování hodnot.
use axum::response::Html;
use polars::prelude::*;

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub fn pace(speed_ms: Option<f64>) -> String {
    match speed_ms {
        Some(v) if v > 0.1 => {
            let s = (1000.0 / v).round() as i64;
            format!("{}:{:02}", s / 60, s % 60)
        }
        _ => "–".into(),
    }
}

pub fn hms(sec: Option<f64>) -> String {
    match sec {
        Some(s) => {
            let s = s.round() as i64;
            if s >= 3600 {
                format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
            } else {
                format!("{}:{:02}", s / 60, s % 60)
            }
        }
        None => "–".into(),
    }
}

pub fn num(v: Option<f64>, dec: usize) -> String {
    v.map(|x| format!("{x:.dec$}")).unwrap_or_else(|| "–".into())
}

pub fn col_f64(df: &DataFrame, name: &str) -> Vec<Option<f64>> {
    df.column(name)
        .ok()
        .and_then(|c| c.cast(&DataType::Float64).ok())
        .and_then(|c| c.f64().ok().map(|ca| ca.into_iter().collect()))
        .unwrap_or_default()
}

pub fn col_str(df: &DataFrame, name: &str) -> Vec<String> {
    df.column(name)
        .ok()
        .and_then(|c| c.str().ok().map(|ca| ca.into_iter().map(|x| x.unwrap_or("").to_string()).collect()))
        .unwrap_or_default()
}

pub fn bars_svg(labels: &[String], vals: &[Option<f64>]) -> String {
    bars_svg_titled(labels, vals, "Týdenní objem")
}

/// Sloupcový graf s vlastním popiskem pro čtečky obrazovky.
pub fn bars_svg_titled(labels: &[String], vals: &[Option<f64>], title: &str) -> String {
    let max = vals.iter().flatten().cloned().fold(1.0_f64, f64::max);
    let w = 36.0;
    let h = 120.0;
    let mut s = format!(
        "<svg viewBox=\"0 0 {} {}\" width=\"100%\" role=\"img\" aria-label=\"{}\">",
        w * labels.len() as f64,
        h + 30.0,
        esc(title)
    );
    for (i, (l, v)) in labels.iter().zip(vals).enumerate() {
        let v = v.unwrap_or(0.0);
        let bh = v / max * h;
        let x = i as f64 * w;
        s += &format!(
            "<rect x=\"{:.0}\" y=\"{:.0}\" width=\"{:.0}\" height=\"{:.0}\" fill=\"#3b82f6\"/>\
             <text x=\"{:.0}\" y=\"{:.0}\" font-size=\"9\" text-anchor=\"middle\">{:.0}</text>\
             <text x=\"{:.0}\" y=\"{:.0}\" font-size=\"8\" text-anchor=\"middle\">{}</text>",
            x + 4.0,
            h - bh + 12.0,
            w - 8.0,
            bh,
            x + w / 2.0,
            h - bh + 8.0,
            v,
            x + w / 2.0,
            h + 24.0,
            esc(l.rsplit('-').next().unwrap_or(l))
        );
    }
    s + "</svg>"
}

pub const CSS: &str = "body{font:15px system-ui;max-width:980px;margin:1rem auto;padding:0 1rem;color:#111}\
table{border-collapse:collapse;width:100%;margin:.5rem 0 1.5rem}td,th{padding:.3rem .5rem;border-bottom:1px solid #ddd;text-align:right}\
td:first-child,th:first-child,td.l,th.l{text-align:left}h2{margin:1.5rem 0 .3rem}h3{margin:1.2rem 0 .2rem}nav a{margin-right:1rem}\
button{font:inherit;padding:.3rem .8rem}.mut{color:#666}.err{color:#b00}.ok{color:#070}\
nav{display:flex;flex-wrap:wrap;align-items:center;gap:.3rem 0}nav .user{margin-left:auto}nav form{display:inline;margin-right:1rem}\
input,select{font:inherit;padding:.25rem}";

/// Stránka se společným layoutem. Menu skládá `Runtime::nav` z jádra a zapnutých modulů.
pub fn page(nav: &[(String, String)], title: &str, body: String) -> Html<String> {
    let links: String = nav
        .iter()
        .map(|(label, href)| format!("<a href=\"{}\">{}</a>", esc(href), esc(label)))
        .collect();
    // Přihlášený uživatel: synchronizace, účet, správa uživatelů, odhlášení; CSRF token do formulářů.
    let (user, body) = match crate::auth::current() {
        Some(u) => {
            let mut m = String::from("<span class=\"user\">");
            if u.allows("jobs:run") {
                m += "<form method=\"post\" action=\"/sync\"><button>Synchronizovat</button></form> ";
            }
            if u.allows("users:manage") {
                m += "<a href=\"/uzivatele\">Uživatelé</a><a href=\"/audit\">Audit</a>";
            }
            if u.allows("tokens:manage") {
                m += "<a href=\"/tokeny\">Tokeny</a>";
            }
            m += &format!(
                "<a href=\"/ucet\">{}</a><form method=\"post\" action=\"/odhlasit\"><button>Odhlásit</button></form></span>",
                esc(&u.name)
            );
            let field = format!("<input type=\"hidden\" name=\"csrf\" value=\"{}\">", esc(&u.csrf));
            (with_csrf(&m, &field), with_csrf(&body, &field))
        }
        None if nav.is_empty() => (String::new(), body),
        None => ("<form method=\"post\" action=\"/sync\" style=\"display:inline\"><button>Synchronizovat</button></form>".into(), body),
    };
    Html(format!(
        "<!doctype html><html lang=\"cs\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{}</title><style>{CSS}</style><nav>{links}{user}</nav>{body}</html>",
        esc(title)
    ))
}

/// Vloží skryté pole za otevírací tag každého `<form method="post" …>`.
fn with_csrf(html: &str, field: &str) -> String {
    let mut out = String::with_capacity(html.len() + 256);
    let mut rest = html;
    while let Some(i) = rest.find("<form method=\"post\"") {
        let Some(end) = rest[i..].find('>') else { break };
        out.push_str(&rest[..i + end + 1]);
        out.push_str(field);
        rest = &rest[i + end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatuje_tempo_a_cas() {
        assert_eq!(pace(Some(1000.0 / 330.0)), "5:30");
        assert_eq!(pace(Some(0.0)), "–");
        assert_eq!(hms(Some(3725.0)), "1:02:05");
        assert_eq!(hms(Some(65.0)), "1:05");
        assert_eq!(num(None, 1), "–");
    }

    #[test]
    fn escapuje_html() {
        assert_eq!(esc("<a href=\"x\">&</a>"), "&lt;a href=&quot;x&quot;&gt;&amp;&lt;/a&gt;");
    }
}
