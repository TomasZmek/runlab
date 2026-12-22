//! Úložiště: jeden Parquet soubor na kanonickou tabulku, atomický zápis, upsert podle klíče.
//! Verze schémat jsou v `_meta.json`; `Store::open` při startu spustí chybějící migrace.
use crate::{
    migrate,
    schema::{Table, ACTIVITY_STREAMS},
};
use anyhow::{bail, Context, Result};
use polars::prelude::*;
use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};

pub struct Store {
    dir: PathBuf,
    /// Zámek na soubor: čtení-sloučení-zápis jedné tabulky běží vždy jen jednou naráz (#96).
    locks: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>,
}

impl Store {
    /// Otevře složku s daty a převede ji na aktuální verze schémat.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        let store = Store { dir, locks: Mutex::default() };
        migrate::run(&store)?;
        Ok(store)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path(&self, table: &Table) -> PathBuf {
        self.dir.join(format!("{}.parquet", table.name))
    }

    pub fn exists(&self, table: &Table) -> bool {
        self.path(table).exists()
    }

    pub fn read(&self, table: &Table) -> Result<Option<DataFrame>> {
        read_file(&self.path(table))
    }

    /// Zámek souboru; drží se po celou dobu čtení-sloučení-zápisu. Čtení zámek nepotřebuje:
    /// soubor se nahrazuje přejmenováním, čtenář vidí buď starou, nebo novou verzi.
    fn lock(&self, path: &Path) -> Arc<Mutex<()>> {
        self.locks.lock().unwrap_or_else(|e| e.into_inner()).entry(path.to_path_buf()).or_default().clone()
    }

    /// Přizpůsobí nové řádky schématu, sloučí je se stávajícími (novější vyhrává) a atomicky zapíše.
    pub fn upsert(&self, table: &Table, new: DataFrame) -> Result<DataFrame> {
        let new = conform(table, new)?;
        let path = self.path(table);
        let lock = self.lock(&path);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let keys: Vec<String> = table.key.iter().map(|k| k.to_string()).collect();
        let merged = match self.read(table)? {
            Some(old) => conform(table, old)?
                .vstack(&new)?
                .unique_stable(Some(&keys), UniqueKeepStrategy::Last, None)?,
            None => new,
        };
        write_file(&path, merged)
    }

    /// Nahradí řádky splňující `old` novými (např. okno kalendáře po novém načtení); soubor zapíše
    /// i prázdný, ať je vidět, že načtení proběhlo.
    pub fn replace(&self, table: &Table, old: Expr, new: DataFrame) -> Result<DataFrame> {
        let new = conform(table, new)?;
        let path = self.path(table);
        let lock = self.lock(&path);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let merged = match self.read(table)? {
            Some(df) => conform(table, df)?.lazy().filter(old.not()).collect()?.vstack(&new)?,
            None => new,
        };
        write_file(&path, merged)
    }

    /// Smaže řádky daného zdroje (výslovná akce při odebrání modulu). Vrací počet smazaných.
    pub fn delete_source(&self, table: &Table, source: &str) -> Result<usize> {
        if table.column("source").is_none() {
            bail!("tabulka {} nemá sloupec source", table.name);
        }
        let lock = self.lock(&self.path(table));
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let Some(df) = self.read(table)? else { return Ok(0) };
        let before = df.height();
        let kept = df.lazy().filter(col("source").neq(lit(source))).collect()?;
        let removed = before - kept.height();
        if removed > 0 {
            write_file(&self.path(table), kept)?;
        }
        Ok(removed)
    }

    /// Smaže řádky podle `id` (ruční mazání jednotlivých záznamů). Vrací počet smazaných.
    pub fn delete_ids(&self, table: &Table, ids: &[String]) -> Result<usize> {
        if table.column("id").is_none() {
            bail!("tabulka {} nemá sloupec id", table.name);
        }
        let lock = self.lock(&self.path(table));
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let Some(df) = self.read(table)? else { return Ok(0) };
        let before = df.height();
        let keep: Vec<bool> = df
            .column("id")?
            .str()?
            .into_iter()
            .map(|v| !v.is_some_and(|v| ids.iter().any(|x| x == v)))
            .collect();
        let kept = df.filter(&BooleanChunked::from_slice("keep".into(), &keep))?;
        let removed = before - kept.height();
        if removed > 0 {
            write_file(&self.path(table), kept)?;
        }
        Ok(removed)
    }

    /// Soubor časové řady aktivity; id se převede na bezpečné jméno souboru.
    pub fn stream_path(&self, activity_id: &str) -> PathBuf {
        let safe: String =
            activity_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        self.dir.join(ACTIVITY_STREAMS.name).join(format!("{safe}.parquet"))
    }

    pub fn has_stream(&self, activity_id: &str) -> bool {
        self.stream_path(activity_id).exists()
    }

    /// Zapíše (přepíše) časovou řadu aktivity. Prázdná řada značí „staženo, Garmin nic nedal“.
    pub fn write_stream(&self, activity_id: &str, df: DataFrame) -> Result<()> {
        let df = conform(&ACTIVITY_STREAMS, df)?;
        let ok = df.column("activity_id")?.str()?.into_iter().all(|v| v == Some(activity_id));
        if !ok {
            bail!("časová řada patří jiné aktivitě");
        }
        let path = self.stream_path(activity_id);
        std::fs::create_dir_all(path.parent().unwrap())?;
        let lock = self.lock(&path);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        write_file(&path, df)?;
        Ok(())
    }

    pub fn read_stream(&self, activity_id: &str) -> Result<Option<DataFrame>> {
        read_file(&self.stream_path(activity_id))
    }

    pub(crate) fn meta_path(&self) -> PathBuf {
        self.dir.join("_meta.json")
    }

    /// Verze schémat uložených tabulek (chybějící tabulka = není v mapě).
    pub(crate) fn versions(&self) -> Result<BTreeMap<String, u32>> {
        let p = self.meta_path();
        if !p.exists() {
            return Ok(BTreeMap::new());
        }
        let raw = std::fs::read_to_string(&p)?;
        let v: serde_json::Value = serde_json::from_str(&raw).context("_meta.json")?;
        Ok(v.get("tables")
            .and_then(|t| serde_json::from_value(t.clone()).ok())
            .unwrap_or_default())
    }

    pub(crate) fn save_versions(&self, versions: &BTreeMap<String, u32>) -> Result<()> {
        let raw = serde_json::to_string_pretty(&serde_json::json!({ "tables": versions }))?;
        let tmp = self.meta_path().with_extension("json.tmp");
        std::fs::write(&tmp, raw)?;
        std::fs::rename(&tmp, self.meta_path())?;
        Ok(())
    }
}

/// Přizpůsobí data schématu: doplní chybějící sloupce jako null, přetypuje, seřadí podle schématu.
/// Neznámý sloupec nebo null v klíči je chyba: moduly schéma kanonických tabulek nemění.
pub fn conform(table: &Table, df: DataFrame) -> Result<DataFrame> {
    for name in df.get_column_names() {
        if table.column(name.as_str()).is_none() {
            bail!("sloupec {name} není ve schématu tabulky {}", table.name);
        }
    }
    let height = df.height();
    let mut cols = Vec::with_capacity(table.columns.len());
    for c in table.columns {
        let dtype = c.kind.dtype();
        let col = match df.column(c.name) {
            Ok(existing) => existing
                .cast(&dtype)
                .with_context(|| format!("{}.{} nejde převést na {dtype}", table.name, c.name))?,
            Err(_) => Column::full_null(c.name.into(), height, &dtype),
        };
        if table.key.contains(&c.name) && col.null_count() > 0 {
            bail!("klíč {}.{} obsahuje prázdné hodnoty", table.name, c.name);
        }
        cols.push(col);
    }
    Ok(DataFrame::new(cols)?)
}

pub(crate) fn read_file(path: &Path) -> Result<Option<DataFrame>> {
    if !path.exists() {
        return Ok(None);
    }
    Ok(Some(ParquetReader::new(File::open(path)?).finish()?))
}

pub(crate) fn write_file(path: &Path, mut df: DataFrame) -> Result<DataFrame> {
    // jedinečný dočasný soubor: ani dva zápisy mimo zámek se nepotkají v jednom souboru (#96)
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let tmp = path.with_extension(format!("parquet.{}-{}.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let res = File::create(&tmp)
        .map_err(anyhow::Error::from)
        .and_then(|f| ParquetWriter::new(f).finish(&mut df).map_err(anyhow::Error::from))
        .and_then(|_| std::fs::rename(&tmp, path).map_err(anyhow::Error::from));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res.map(|_| df)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::schema::{ACTIVITIES, HEALTH_DAILY};

    /// Dočasná složka, která se po testu smaže.
    pub struct TempDir(pub PathBuf);
    impl TempDir {
        pub fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("runlab-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn health(source: &str, dates: &[&str], hrv: &[f64]) -> DataFrame {
        df!(
            "athlete_id" => vec![1i64; dates.len()],
            "source" => vec![source; dates.len()],
            "date" => dates,
            "hrv_avg" => hrv,
        )
        .unwrap()
    }

    #[test]
    fn upsert_nahradi_radek_podle_klice_a_doplni_sloupce() {
        let dir = TempDir::new("upsert");
        let s = Store::open(&dir.0).unwrap();
        s.upsert(&HEALTH_DAILY, health("a", &["2026-01-01", "2026-01-02"], &[50.0, 51.0])).unwrap();
        let merged = s
            .upsert(&HEALTH_DAILY, health("a", &["2026-01-02", "2026-01-03"], &[61.0, 52.0]))
            .unwrap();
        assert_eq!(merged.height(), 3);
        assert_eq!(merged.width(), HEALTH_DAILY.columns.len());
        let back = s.read(&HEALTH_DAILY).unwrap().unwrap();
        let hrv: Vec<_> = back.column("hrv_avg").unwrap().f64().unwrap().into_iter().flatten().collect();
        assert!(hrv.contains(&61.0) && !hrv.contains(&51.0));
        assert_eq!(back.column("rhr").unwrap().null_count(), 3);
        assert!(std::fs::read_dir(&dir.0).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".tmp")));
    }

    #[test]
    fn ruzne_zdroje_se_neprepisuji() {
        let dir = TempDir::new("sources");
        let s = Store::open(&dir.0).unwrap();
        s.upsert(&HEALTH_DAILY, health("a", &["2026-01-01"], &[50.0])).unwrap();
        let merged = s.upsert(&HEALTH_DAILY, health("b", &["2026-01-01"], &[55.0])).unwrap();
        assert_eq!(merged.height(), 2);
        assert_eq!(s.delete_source(&HEALTH_DAILY, "b").unwrap(), 1);
        assert_eq!(s.read(&HEALTH_DAILY).unwrap().unwrap().height(), 1);
    }

    #[test]
    fn odmitne_neznamy_sloupec_a_prazdny_klic() {
        let bad = df!("id" => ["x"], "athlete_id" => [1i64], "kolo" => [1i64]).unwrap();
        assert!(conform(&ACTIVITIES, bad).is_err());
        let no_key = df!("athlete_id" => [1i64], "source" => ["a"]).unwrap();
        assert!(conform(&ACTIVITIES, no_key).is_err());
    }

    #[test]
    fn soubezne_zapisy_do_jedne_tabulky() {
        // #96: dříve se zápisy potkaly v jednom .tmp souboru a tabulka se poškodila
        let dir = TempDir::new("souběh");
        let s = std::sync::Arc::new(Store::open(&dir.0).unwrap());
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let s = s.clone();
                std::thread::spawn(move || {
                    for i in 0..10 {
                        let date = format!("2026-{:02}-{:02}", t + 1, i + 1);
                        s.upsert(&HEALTH_DAILY, health("a", &[date.as_str()], &[i as f64])).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(s.read(&HEALTH_DAILY).unwrap().unwrap().height(), 80, "žádný zápis se neztratil");
        let tmp: Vec<_> = std::fs::read_dir(&dir.0).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).collect();
        assert!(tmp.is_empty(), "nezůstal dočasný soubor");
    }
}
