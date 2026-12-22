//! Pomocné funkce: sloupce tabulek, formát času a jednoduchý layout přihlašovacích stránek.
use axum::response::Html;
use polars::prelude::*;

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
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

pub const CSS: &str = "body{font:15px system-ui;max-width:980px;margin:1rem auto;padding:0 1rem;color:#111}\
table{border-collapse:collapse;width:100%;margin:.5rem 0 1.5rem}td,th{padding:.3rem .5rem;border-bottom:1px solid #ddd;text-align:right}\
td:first-child,th:first-child,td.l,th.l{text-align:left}h2{margin:1.5rem 0 .3rem}h3{margin:1.2rem 0 .2rem}nav a{margin-right:1rem}\
button{font:inherit;padding:.3rem .8rem}.mut{color:#666}.err{color:#b00}.ok{color:#070}\
nav{display:flex;flex-wrap:wrap;align-items:center;gap:.3rem 0}nav .user{margin-left:auto}nav form{display:inline;margin-right:1rem}\
input,select{font:inherit;padding:.25rem}";

/// Jednoduchá stránka (přihlášení, první spuštění); vše ostatní je webová aplikace pod `/app`.
pub fn page(title: &str, body: String) -> Html<String> {
    Html(format!(
        "<!doctype html><html lang=\"cs\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{}</title><style>{CSS}</style>{body}</html>",
        esc(title)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatuje_cas() {
        assert_eq!(hms(Some(3725.0)), "1:02:05");
        assert_eq!(hms(Some(65.0)), "1:05");
    }

    #[test]
    fn escapuje_html() {
        assert_eq!(esc("<a href=\"x\">&</a>"), "&lt;a href=&quot;x&quot;&gt;&amp;&lt;/a&gt;");
    }
}
