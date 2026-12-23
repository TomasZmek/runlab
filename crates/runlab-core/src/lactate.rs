//! Import protokolu laktátového testu z PDF (#110). Zatím umí protokol programu VitMed
//! („Vyšetření laktátové křivky“): tréninkové zóny, aerobní a anaerobní práh, kroky testu.
//! Jméno a datum narození se z protokolu nečtou.
use crate::zones::{Step, ZoneSet};
use anyhow::{bail, Context, Result};
use regex::Regex;
use serde::Serialize;

/// Výsledek importu: návrh k uložení (uživatel ho před uložením zkontroluje), datum testu a upozornění.
#[derive(Serialize, Debug, PartialEq)]
pub struct Imported {
    pub valid_from: Option<String>,
    #[serde(flatten)]
    pub zones: ZoneSet,
    pub warnings: Vec<String>,
}

/// Text z PDF (bez OCR: skenovaný protokol text nemá).
pub fn pdf_text(bytes: &[u8]) -> Result<String> {
    if !bytes.starts_with(b"%PDF") {
        bail!("soubor není PDF");
    }
    pdf_extract::extract_text_from_mem(bytes).context("PDF se nepodařilo přečíst")
}

fn num(s: &str) -> Option<f64> {
    s.trim().replace(',', ".").parse().ok()
}

/// Rozebere text protokolu. Sloupce bývají podle PDF slepené bez mezer a v opačném pořadí,
/// proto každý řádek zkouší oba tvary; čísla mají pevný počet desetinných míst.
pub fn parse(text: &str) -> Result<Imported> {
    let zone = Regex::new(r"^Z\s*([1-5])\s+(\d{2,3})\s+(\d{2,3}|a\s+výše)$").unwrap();
    let date = Regex::new(r"(\d{1,2})\.(\d{1,2})\.(\d{4})").unwrap();
    // krok testu: rychlost, tempo, tep, laktát (nebo obráceně a slepené: laktát, tep, tempo, rychlost)
    let step_fwd = Regex::new(r"^(\d{1,2},\d)\s*(\d{1,2}:\d\d)\s*(\d{2,3})\s*(\d{1,2},\d\d)$").unwrap();
    let step_rev = Regex::new(r"^(\d{1,2},\d\d)\s*(\d{2,3})\s*(\d\d:\d\d)\s*(\d{1,2},\d)$").unwrap();
    // práh: název, laktát, tep, rychlost, tempo (nebo slepené: tempo, rychlost, tep, laktát, název)
    let thr_fwd = Regex::new(r"^(\D+?)\s*(\d{1,2},\d\d)\s*(\d{2,3})\s*(\d{1,2},\d)\s*(\d{1,2}:\d\d)$").unwrap();
    let thr_rev = Regex::new(r"^(\d{1,2}:\d\d)\s*(\d{1,2},\d)\s*(\d{2,3})\s*(\d{1,2},\d\d)\s*(\D+)$").unwrap();
    let rest = Regex::new(r"Klidový laktát:\s*(\d{1,2},\d+)").unwrap();

    let mut from = [None; 5];
    let mut z = ZoneSet::default();
    let mut valid_from = None;
    let mut warnings = vec![];
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(c) = zone.captures(line) {
            let i: usize = c[1].parse().unwrap_or(1) - 1;
            from[i] = num(&c[2]);
        } else if let Some(c) = step_fwd.captures(line) {
            z.steps.push(Step { speed: num(&c[1]), hr: num(&c[3]), lactate: num(&c[4]) });
        } else if let Some(c) = step_rev.captures(line) {
            z.steps.push(Step { speed: num(&c[4]), hr: num(&c[2]), lactate: num(&c[1]) });
        } else if let Some((name, hr, speed)) = thr_fwd
            .captures(line)
            .map(|c| (c[1].to_lowercase(), num(&c[3]), num(&c[4])))
            .or_else(|| thr_rev.captures(line).map(|c| (c[5].to_lowercase(), num(&c[3]), num(&c[2]))))
        {
            if name.contains("anaerob") {
                (z.lt2, z.lt2_speed) = (hr, speed);
            } else if name.contains("aerob") {
                (z.lt1, z.lt1_speed) = (hr, speed);
            }
        } else if let Some(c) = rest.captures(line) {
            z.resting_lactate = num(&c[1]);
        } else if valid_from.is_none() && !line.contains("nar.") {
            // datum vyšetření (řádek s datem narození se přeskočí)
            if let Some(c) = date.captures(line) {
                let d = chrono::NaiveDate::from_ymd_opt(c[3].parse()?, c[2].parse()?, c[1].parse()?);
                valid_from = d.map(|d| d.to_string());
            }
        }
    }
    if from.iter().all(Option::is_none) {
        bail!("v PDF nejsou tréninkové zóny (tabulka „Z 1 … Z 5“); umím zatím protokol VitMed");
    }
    for (i, f) in from.iter().enumerate() {
        match f {
            Some(v) => z.from[i] = *v,
            None => warnings.push(format!("chybí začátek zóny Z{}", i + 1)),
        }
    }
    if z.lt1.is_none() || z.lt2.is_none() {
        warnings.push("prahy (aerobní a anaerobní) se nepodařilo přečíst".into());
    }
    if valid_from.is_none() {
        warnings.push("datum vyšetření se nepodařilo přečíst".into());
    }
    z.note = "laktátový test (import z PDF)".into();
    Ok(Imported { valid_from, zones: z, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Syntetický protokol ve tvaru, jak ho z PDF VitMed vrací pdf-extract (vymyšlené hodnoty).
    const SLEPENY: &str = "Vyšetření laktátové křivky\nNOVÁK Jan, nar. 01.02.1990\nBěžecký trenažer, 15.03.2026\n\
        Klidový laktát: 1,05\n Laktát (mmol/l)TF (tepy/min)Čas/1kmRychlost (km/h)\n 1,2010008:348,0\n 1,309806:409,0\n\
        3,8017004:1714,0\nPrahy\n 05:2111,21452,00Aerobní práh\n 04:3713,01563,00Smíšená zóna\n 04:2413,61664,00Anaerobní práh\n\
        Tréninkové zóny\nZ 1 100 120\nZ 2 121 140\nZ 3 141 150\nZ 4 151 160\nZ 5 161 a výše\n";

    #[test]
    fn protokol_vitmed() {
        let r = parse(SLEPENY).unwrap();
        assert_eq!(r.valid_from.as_deref(), Some("2026-03-15"), "ne datum narození");
        assert_eq!(r.zones.from, [100.0, 121.0, 141.0, 151.0, 161.0]);
        assert_eq!((r.zones.lt1, r.zones.lt1_speed), (Some(145.0), Some(11.2)));
        assert_eq!((r.zones.lt2, r.zones.lt2_speed), (Some(166.0), Some(13.6)));
        assert_eq!(r.zones.resting_lactate, Some(1.05));
        assert_eq!(r.zones.steps.len(), 3);
        assert_eq!(r.zones.steps[1], Step { speed: Some(9.0), hr: Some(98.0), lactate: Some(1.3) }, "dvouciferný tep");
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert!(r.zones.check().is_ok());
    }

    #[test]
    fn protokol_s_mezerami() {
        let t = "Vyšetření: Běžecký trenažer, 2.4.2026\n7,0 08:34 110 1,33\nAerobní práh 2,00 149 11,5 05:12\n\
                 Anaerobní práh 4,00 163 13,6 04:24\nZ 1 110 130\nZ 2 131 143\nZ 3 144 153\nZ 4 154 159\nZ 5 160 a výše";
        let r = parse(t).unwrap();
        assert_eq!(r.valid_from.as_deref(), Some("2026-04-02"));
        assert_eq!((r.zones.lt1, r.zones.lt2), (Some(149.0), Some(163.0)));
        assert_eq!(r.zones.steps[0], Step { speed: Some(7.0), hr: Some(110.0), lactate: Some(1.33) });
    }

    #[test]
    fn bez_zon_chyba_a_neuplne_upozorneni() {
        assert!(parse("nějaký jiný dokument 1.1.2026").is_err());
        let r = parse("Z 1 100 120\nZ 2 121 140").unwrap();
        assert!(r.warnings.iter().any(|w| w.contains("Z3")) && r.warnings.iter().any(|w| w.contains("datum")));
        assert!(pdf_text(b"neni pdf").is_err());
    }
}
