//! Migrace uložených dat na aktuální verze schémat (`schema::Table::version`).
//!
//! Verze 0 = data z doby před kanonickým modelem: `activities.parquet` s číselným `id` od Garminu
//! a `wellness.parquet`. Obojí pochází z Garmin mostu, dostane `source = garmin-bridge`.
use crate::{
    schema::{self, record_id, DEFAULT_ATHLETE, TABLES},
    store::{read_file, write_file, Store},
};
use anyhow::{bail, Result};
use polars::prelude::*;

const LEGACY_SOURCE: &str = "garmin-bridge";

pub fn run(store: &Store) -> Result<()> {
    let mut versions = store.versions()?;
    if versions.is_empty() {
        legacy_v0(store)?;
    }
    for t in TABLES {
        if !store.exists(t) {
            continue;
        }
        let stored = versions.get(t.name).copied().unwrap_or(t.version);
        if stored > t.version {
            bail!(
                "tabulka {} má verzi {stored}, aplikace zná jen {}; použij novější runlab",
                t.name,
                t.version
            );
        }
        // Sem přibudou migrace mezi verzemi: `if stored < 2 { … }`.
        versions.insert(t.name.to_string(), t.version);
    }
    store.save_versions(&versions)
}

fn legacy_v0(store: &Store) -> Result<()> {
    let dir = store.dir();
    let acts_path = store.path(&schema::ACTIVITIES);
    if let Some(df) = read_file(&acts_path)? {
        if df.column("source").is_err() {
            let backup = dir.join("activities.v0.parquet");
            std::fs::copy(&acts_path, &backup)?;
            let ext: Vec<String> = df
                .column("id")?
                .cast(&DataType::String)?
                .str()?
                .into_iter()
                .map(|v| v.unwrap_or_default().to_string())
                .collect();
            let ids: Vec<String> = ext.iter().map(|e| record_id(LEGACY_SOURCE, e)).collect();
            let n = df.height();
            let mut out = df.drop("id")?;
            out.with_column(Column::new("id".into(), ids))?;
            out.with_column(Column::new("external_id".into(), ext))?;
            out.with_column(Column::new("source".into(), vec![LEGACY_SOURCE; n]))?;
            out.with_column(Column::new("athlete_id".into(), vec![DEFAULT_ATHLETE; n]))?;
            write_file(&acts_path, crate::store::conform(&schema::ACTIVITIES, out)?)?;
            tracing_info(&format!("migrace: activities v0 → v1 ({n} řádků), záloha {}", backup.display()));
        }
    }
    let wellness = dir.join("wellness.parquet");
    if let Some(df) = read_file(&wellness)? {
        let n = df.height();
        let mut out = df;
        out.with_column(Column::new("source".into(), vec![LEGACY_SOURCE; n]))?;
        out.with_column(Column::new("athlete_id".into(), vec![DEFAULT_ATHLETE; n]))?;
        store.upsert(&schema::HEALTH_DAILY, out)?;
        std::fs::rename(&wellness, dir.join("wellness.v0.parquet"))?;
        tracing_info(&format!("migrace: wellness → health_daily ({n} řádků)"));
    }
    Ok(())
}

// Jádro nemá logovací závislost; zprávy o migraci jdou na stderr, který kontejner zachytí.
fn tracing_info(msg: &str) {
    eprintln!("{msg}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{schema::ACTIVITIES, schema::HEALTH_DAILY, store::tests::TempDir};

    #[test]
    fn prevede_stara_data_a_necha_zalohu() {
        let dir = TempDir::new("migrate");
        let legacy_acts = df!(
            "id" => [9001i64, 9002],
            "start" => ["2026-01-05 07:30:00", "2026-01-07 07:30:00"],
            "date" => ["2026-01-05", "2026-01-07"],
            "type" => ["running", "running"],
            "distance_m" => [8000.0, 10000.0],
        )
        .unwrap();
        write_file(&dir.0.join("activities.parquet"), legacy_acts).unwrap();
        let legacy_well = df!("date" => ["2026-01-05"], "hrv_avg" => [55.0], "rhr" => [48.0]).unwrap();
        write_file(&dir.0.join("wellness.parquet"), legacy_well).unwrap();

        let s = Store::open(&dir.0).unwrap();
        let acts = s.read(&ACTIVITIES).unwrap().unwrap();
        let ids: Vec<_> = acts.column("id").unwrap().str().unwrap().into_iter().flatten().collect();
        assert_eq!(ids, ["garmin-bridge:9001", "garmin-bridge:9002"]);
        assert_eq!(acts.column("athlete_id").unwrap().i64().unwrap().get(0), Some(1));
        let health = s.read(&HEALTH_DAILY).unwrap().unwrap();
        assert_eq!(health.height(), 1);
        assert!(dir.0.join("activities.v0.parquet").exists());
        assert!(dir.0.join("wellness.v0.parquet").exists());
        assert!(!dir.0.join("wellness.parquet").exists());
        assert_eq!(s.versions().unwrap().get("activities"), Some(&1));

        // druhé otevření už nic nemění
        drop(s);
        let s = Store::open(&dir.0).unwrap();
        assert_eq!(s.read(&ACTIVITIES).unwrap().unwrap().height(), 2);
    }

    #[test]
    fn odmitne_novejsi_schema() {
        let dir = TempDir::new("newer");
        let s = Store::open(&dir.0).unwrap();
        s.upsert(&HEALTH_DAILY, df!("athlete_id" => [1i64], "source" => ["a"], "date" => ["2026-01-01"]).unwrap())
            .unwrap();
        let mut v = s.versions().unwrap();
        v.insert("health_daily".into(), 99);
        s.save_versions(&v).unwrap();
        drop(s);
        assert!(Store::open(&dir.0).is_err());
    }
}
