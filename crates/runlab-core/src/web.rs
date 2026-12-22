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

/// Vzhled přihlašovacích stránek: stejné design tokeny jako webová aplikace (`web/src/app.css`).
pub const CSS: &str = ":root{--bg:#f4f5f7;--surface:#fff;--line:#e5e7eb;--text:#0f172a;--text-2:#475569;--muted:#64748b;\
--accent:#ea580c;--accent-strong:#c2410c;--accent-soft:#fff1e8;--bad:#b91c1c;--bad-soft:#fef2f2;--radius:16px;--radius-sm:10px;color-scheme:light}\
:root[data-theme=dark]{--bg:#0b1120;--surface:#111827;--line:#1f2937;--text:#e5e7eb;--text-2:#cbd5e1;--muted:#94a3b8;\
--accent:#fb923c;--accent-strong:#fdba74;--accent-soft:#2a1a10;--bad:#f87171;--bad-soft:#2a1215;--on-accent:#1a0d05;color-scheme:dark}\
@media (prefers-color-scheme:dark){:root:not([data-theme=light]){--bg:#0b1120;--surface:#111827;--line:#1f2937;--text:#e5e7eb;\
--text-2:#cbd5e1;--muted:#94a3b8;--accent:#fb923c;--accent-strong:#fdba74;--accent-soft:#2a1a10;--bad:#f87171;--bad-soft:#2a1215;--on-accent:#1a0d05;color-scheme:dark}}\
*{box-sizing:border-box}html,body{margin:0;min-height:100%}\
body{font:15px/1.5 'Inter Variable',Inter,system-ui,-apple-system,'Segoe UI',sans-serif;background:var(--bg);color:var(--text);\
display:flex;align-items:center;justify-content:center;min-height:100vh;padding:24px 16px}\
.auth{width:100%;max-width:400px}\
.brand{display:flex;align-items:center;justify-content:center;gap:10px;margin-bottom:20px;font-size:22px;font-weight:700;letter-spacing:-.02em}\
.card{background:var(--surface);border:1px solid var(--line);border-radius:var(--radius);padding:28px 24px;box-shadow:0 1px 2px rgb(15 23 42/.04)}\
h1{font-size:20px;margin:0 0 6px;letter-spacing:-.01em}.lead{color:var(--muted);margin:0 0 20px;font-size:14px}\
form{display:grid;gap:14px}label{display:grid;gap:6px;font-size:13px;font-weight:500;color:var(--text-2)}\
input{font:inherit;font-size:15px;padding:10px 12px;border:1px solid var(--line);border-radius:var(--radius-sm);background:var(--surface);color:var(--text);width:100%}\
input:focus{outline:none;border-color:var(--accent);box-shadow:0 0 0 3px var(--accent-soft)}\
button{font:inherit;font-weight:600;margin-top:6px;padding:11px 16px;border:0;border-radius:var(--radius-sm);background:var(--accent);color:var(--on-accent,#fff);cursor:pointer}\
button:hover{background:var(--accent-strong)}\
.err{margin:0 0 16px;padding:10px 12px;border-radius:var(--radius-sm);background:var(--bad-soft);color:var(--bad);font-size:14px}\
.hint{color:var(--muted);font-size:13px;text-align:center;margin:16px 0 0}code{font-size:13px}";

/// Logo jako v menu aplikace.
const LOGO: &str = "<svg width=\"32\" height=\"32\" viewBox=\"0 0 28 28\" aria-hidden=\"true\"><rect width=\"28\" height=\"28\" rx=\"8\" fill=\"var(--accent)\"/>\
<path d=\"M7 19c3-8 6-10 7-10s2 6 7-1\" stroke=\"#fff\" stroke-width=\"2.4\" fill=\"none\" stroke-linecap=\"round\"/></svg>";

/// Světlý / tmavý režim podle volby v aplikaci (`localStorage` `runlab-theme`), jinak podle systému.
const THEME_JS: &str = "try{var m=localStorage.getItem('runlab-theme');if(m)document.documentElement.dataset.theme=m}catch(e){}";

/// Přihlašovací stránka (přihlášení, ověřovací kód, první spuštění): karta s logem uprostřed.
/// Vše ostatní je webová aplikace pod `/app`.
pub fn page(title: &str, body: String) -> Html<String> {
    Html(format!(
        "<!doctype html><html lang=\"cs\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{} · runlab</title><script>{THEME_JS}</script><style>{CSS}</style></head>\
         <body><main class=\"auth\"><div class=\"brand\">{LOGO}<span>runlab</span></div><div class=\"card\">{body}</div></main></body></html>",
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
