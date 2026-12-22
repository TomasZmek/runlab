//! OCR protokolu složení těla (#112) přes Tesseract (příkaz `tesseract` v obrazu runlab).
//!
//! Protokol ioi 353 má pevné rozložení, takže každé pole má své místo na stránce (souřadnice
//! v šabloně 794 × 1123 bodů, přepočtené na velikost obrázku). Hodnota se bere z rozpoznaných
//! slov v tom místě (řídké OCR celé stránky), jinak z výřezu jen s číslicemi; vždy se kontroluje
//! rozsah. Jméno ani ID se nečtou.
use anyhow::{bail, Context, Result};
use image::{imageops::FilterType, DynamicImage, GrayImage};
use regex::Regex;
use serde::Serialize;
use std::{collections::BTreeMap, path::PathBuf, process::Command};

/// Šířka a výška šablony (protokol exportovaný jako A4 obrázek).
const TPL: (f64, f64) = (794.0, 1123.0);

/// Pole protokolu: sloupec, oblast v šabloně (x0, y0, x1, y1), desetinná místa, rozsah.
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    area: (f64, f64, f64, f64),
    decimals: u32,
    range: (f64, f64),
}

const fn fd(key: &'static str, label: &'static str, area: (f64, f64, f64, f64), decimals: u32, range: (f64, f64)) -> Field {
    Field { key, label, area, decimals, range }
}

/// Pole protokolu ioi 353. U sloupcových grafů (BMI, % tuku, viscerální tuk) se hodnota posouvá
/// s délkou sloupce, proto je oblast celý řádek grafu (bez stupnice nad ním).
pub static FIELDS: &[Field] = &[
    fd("height_cm", "výška", (125.0, 178.0, 175.0, 198.0), 1, (100.0, 250.0)),
    fd("weight_kg", "hmotnost", (125.0, 200.0, 175.0, 220.0), 1, (30.0, 300.0)),
    fd("lean_mass_kg", "hmota bez tuku (LBM)", (44.0, 338.0, 100.0, 358.0), 1, (20.0, 200.0)),
    fd("fat_mass_kg", "tělesný tuk", (380.0, 338.0, 425.0, 358.0), 1, (1.0, 150.0)),
    fd("muscle_mass_kg", "svalová hmota (SLM)", (44.0, 391.0, 100.0, 411.0), 1, (10.0, 150.0)),
    fd("minerals_kg", "minerály", (265.0, 391.0, 305.0, 411.0), 1, (1.0, 15.0)),
    fd("water_kg", "voda (TBW)", (44.0, 444.0, 100.0, 464.0), 1, (10.0, 120.0)),
    fd("protein_kg", "proteiny", (152.0, 444.0, 200.0, 464.0), 1, (2.0, 40.0)),
    fd("bmi", "BMI", (225.0, 621.0, 480.0, 641.0), 1, (10.0, 70.0)),
    fd("body_fat_pct", "% tuku", (225.0, 653.0, 480.0, 673.0), 1, (2.0, 70.0)),
    fd("visceral_level", "viscerální tuk (hladina)", (225.0, 771.0, 480.0, 793.0), 0, (1.0, 30.0)),
    fd("visceral_area_cm2", "viscerální tuk (plocha)", (225.0, 797.0, 480.0, 819.0), 0, (10.0, 400.0)),
    fd("waist_cm", "obvod pasu", (105.0, 818.0, 160.0, 838.0), 1, (40.0, 200.0)),
    fd("whr", "WHR", (340.0, 818.0, 385.0, 838.0), 2, (0.5, 1.5)),
    fd("bmr_kcal", "bazální metabolismus", (170.0, 1004.0, 215.0, 1026.0), 0, (800.0, 4000.0)),
    fd("tee_kcal", "celkový výdej (TEE)", (395.0, 1004.0, 440.0, 1026.0), 0, (800.0, 6000.0)),
    fd("body_age", "metabolický věk", (118.0, 1035.0, 148.0, 1057.0), 0, (10.0, 100.0)),
    fd("impedance", "impedance", (265.0, 1035.0, 302.0, 1057.0), 0, (100.0, 1500.0)),
];

/// Oblast data měření (řádek „Datum“).
const DATE_AREA: (f64, f64, f64, f64) = (120.0, 152.0, 260.0, 176.0);

/// Rozpoznané slovo s obdélníkem v pixelech obrázku.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Imported {
    pub date: Option<String>,
    pub values: BTreeMap<&'static str, f64>,
    pub warnings: Vec<String>,
}

/// Číslo z textu OCR pro pole s `decimals` desetinnými místy. OCR čárku občas ztratí
/// („814“ místo „81,4“): když chybí, doplní se podle očekávaného počtu desetinných míst.
pub fn number(text: &str, decimals: u32, range: (f64, f64)) -> Option<f64> {
    let t: String = text.chars().filter(|c| c.is_ascii_digit() || *c == ',' || *c == '.').collect();
    let t = t.trim_matches(|c| c == ',' || c == '.');
    if t.is_empty() {
        return None;
    }
    let digits: String = t.chars().filter(char::is_ascii_digit).collect();
    let sep = t.rfind([',', '.']);
    let v = match sep {
        Some(i) if (t.len() - i - 1) as u32 == decimals && decimals > 0 => t.replace(',', ".").replacen('.', "", t.matches(['.', ',']).count() - 1).parse().ok()?,
        _ => digits.parse::<f64>().ok()? / 10f64.powi(decimals as i32),
    };
    (range.0..=range.1).contains(&v).then_some(v)
}

/// Hodnota pole ze slov, jejichž střed leží v oblasti pole (oblast už v pixelech obrázku).
fn from_words(words: &[Word], area: (f64, f64, f64, f64), f: &Field) -> Option<f64> {
    words
        .iter()
        .filter(|w| {
            let (cx, cy) = (w.x + w.w / 2.0, w.y + w.h / 2.0);
            cx >= area.0 && cx <= area.2 && cy >= area.1 && cy <= area.3
        })
        .find_map(|w| number(&w.text, f.decimals, f.range))
}

/// Výstup `tesseract … tsv` → slova (jen s textem).
pub fn parse_tsv(tsv: &str, scale: f64) -> Vec<Word> {
    tsv.lines()
        .skip(1)
        .filter_map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            if c.len() < 12 || c[11].trim().is_empty() {
                return None;
            }
            let n = |i: usize| c[i].parse::<f64>().ok().map(|v| v / scale);
            Some(Word { text: c[11].trim().to_string(), x: n(6)?, y: n(7)?, w: n(8)?, h: n(9)? })
        })
        .collect()
}

/// Je k dispozici příkaz `tesseract`?
pub fn available() -> bool {
    Command::new("tesseract").arg("--version").output().is_ok_and(|o| o.status.success())
}

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn tmp_png(img: &GrayImage) -> Result<Tmp> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!("runlab-ocr-{}-{n}.png", std::process::id()));
    img.save(&p).context("dočasný obrázek pro OCR")?;
    Ok(Tmp(p))
}

fn tesseract(img: &GrayImage, args: &[&str]) -> Result<String> {
    let f = tmp_png(img)?;
    let out = Command::new("tesseract").arg(&f.0).arg("stdout").args(args).output().context("OCR (tesseract) není k dispozici")?;
    if !out.status.success() {
        bail!("OCR selhalo: {}", String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or(""));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Výřez oblasti zvětšený pro OCR jen s číslicemi.
fn crop_text(img: &GrayImage, area: (f64, f64, f64, f64)) -> Result<String> {
    let (x0, y0) = (area.0.max(0.0) as u32, area.1.max(0.0) as u32);
    let (w, h) = (((area.2 - area.0) as u32).min(img.width().saturating_sub(x0)), ((area.3 - area.1) as u32).min(img.height().saturating_sub(y0)));
    if w == 0 || h == 0 {
        return Ok(String::new());
    }
    let cut = image::imageops::crop_imm(img, x0, y0, w, h).to_image();
    let big = image::imageops::resize(&cut, w * 4, h * 4, FilterType::CatmullRom);
    let mut canvas = GrayImage::from_pixel(big.width() + 40, big.height() + 40, image::Luma([255]));
    image::imageops::overlay(&mut canvas, &big, 20, 20);
    tesseract(&canvas, &["--psm", "7", "-c", "tessedit_char_whitelist=0123456789,."])
}

/// Rozpozná protokol z obrázku (JPEG nebo PNG).
pub fn recognize(bytes: &[u8]) -> Result<Imported> {
    let img: DynamicImage = image::load_from_memory(bytes).context("soubor není obrázek JPEG ani PNG")?;
    let gray = img.to_luma8();
    let (w, h) = (gray.width() as f64, gray.height() as f64);
    if w < 400.0 || h < 560.0 {
        bail!("obrázek je moc malý ({w}×{h}), potřeba aspoň 400×560 bodů");
    }
    let mut warnings = vec![];
    if ((w / h) - TPL.0 / TPL.1).abs() > 0.05 {
        warnings.push("obrázek nemá poměr stran stránky A4, hodnoty pečlivě zkontroluj (fotku ořízni na stránku)".into());
    }
    let (sx, sy) = (w / TPL.0, h / TPL.1);
    let px = |a: (f64, f64, f64, f64)| (a.0 * sx, a.1 * sy, a.2 * sx, a.3 * sy);

    // řídké OCR celé stránky zvětšené 3×
    let scale = 3.0;
    let big = image::imageops::resize(&gray, (w * scale) as u32, (h * scale) as u32, FilterType::CatmullRom);
    let tsv = tesseract(&big, &["--psm", "11", "tsv"])?;
    let words = parse_tsv(&tsv, scale);
    let all: String = words.iter().map(|w| w.text.to_lowercase()).collect::<Vec<_>>().join(" ");
    if !(all.contains("složení") || all.contains("analýza") || all.contains("hmotnost") || all.contains("b.m.i")) {
        warnings.push("nevypadá to jako protokol složení těla ioi 353, hodnoty pečlivě zkontroluj".into());
    }

    let mut values = BTreeMap::new();
    for f in FIELDS {
        let area = px(f.area);
        let v = match from_words(&words, area, f) {
            Some(v) => Some(v),
            None => number(&crop_text(&gray, area)?, f.decimals, f.range),
        };
        match v {
            Some(v) => {
                values.insert(f.key, v);
            }
            None => warnings.push(format!("nepřečteno: {}", f.label)),
        }
    }

    let date_re = Regex::new(r"(\d{1,2})\.(\d{1,2})\.(\d{4})").unwrap();
    let date_area = px(DATE_AREA);
    let near: String = words
        .iter()
        .filter(|w| w.y + w.h / 2.0 >= date_area.1 && w.y + w.h / 2.0 <= date_area.3)
        .map(|w| w.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let date = date_re
        .captures(&near)
        .and_then(|c| chrono::NaiveDate::from_ymd_opt(c[3].parse().ok()?, c[2].parse().ok()?, c[1].parse().ok()?))
        .map(|d| d.to_string());
    if date.is_none() {
        warnings.push("nepřečteno: datum měření".into());
    }
    Ok(Imported { date, values, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cisla_z_ocr() {
        assert_eq!(number("81,4", 1, (30.0, 300.0)), Some(81.4));
        assert_eq!(number("814", 1, (30.0, 300.0)), Some(81.4), "ztracená čárka");
        assert_eq!(number("642,", 1, (20.0, 200.0)), Some(64.2));
        assert_eq!(number("21.7", 1, (1.0, 150.0)), Some(21.7));
        assert_eq!(number("88,5cm", 1, (40.0, 200.0)), Some(88.5));
        assert_eq!(number("0,86", 2, (0.5, 1.5)), Some(0.86));
        assert_eq!(number("1620", 0, (800.0, 4000.0)), Some(1620.0));
        assert_eq!(number("|12,25", 2, (0.0, 100.0)), Some(12.25));
        assert_eq!(number("2150", 1, (2.0, 70.0)), None, "mimo rozsah");
        assert_eq!(number("abc", 1, (0.0, 10.0)), None);
    }

    #[test]
    fn slova_v_oblasti_pole() {
        // syntetický výstup tesseractu (obrázek zvětšený 2×): hodnota BMI za sloupcem, stupnice nad ním
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
                   5\t1\t1\t1\t1\t1\t610\t1228\t34\t12\t90\t25,0\n\
                   5\t1\t1\t1\t1\t2\t700\t1250\t46\t18\t91\t27,5\n\
                   5\t1\t1\t1\t1\t3\t100\t1250\t46\t18\t91\t\n";
        let words = parse_tsv(tsv, 2.0);
        assert_eq!(words.len(), 2, "prázdná slova pryč");
        let bmi = FIELDS.iter().find(|f| f.key == "bmi").unwrap();
        assert_eq!(from_words(&words, bmi.area, bmi), Some(27.5), "stupnice nad grafem se nepočítá");
    }
}
