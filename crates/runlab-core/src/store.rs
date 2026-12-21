//! Úložiště: jeden Parquet soubor na tabulku. Žádné SQL, analytika přes Polars.
use anyhow::Result;
use polars::prelude::*;
use std::{fs::File, path::Path};

pub fn read(path: &Path) -> Result<Option<DataFrame>> {
    if !path.exists() {
        return Ok(None);
    }
    Ok(Some(ParquetReader::new(File::open(path)?).finish()?))
}

/// Sloučí nové řádky se stávajícími podle klíče (novější vyhrává) a atomicky přepíše soubor.
pub fn upsert(path: &Path, new: DataFrame, key: &str) -> Result<DataFrame> {
    let mut merged = match read(path)? {
        Some(old) => old
            .vstack(&new)?
            .unique_stable(Some(&[key.to_string()]), UniqueKeepStrategy::Last, None)?,
        None => new,
    };
    let tmp = path.with_extension("parquet.tmp");
    ParquetWriter::new(File::create(&tmp)?).finish(&mut merged)?;
    std::fs::rename(&tmp, path)?;
    Ok(merged)
}

/// Objem po týdnech (`period` = "week") nebo měsících ("month"): km, hodiny, počet, průměrný tep.
pub fn volume(activities: &DataFrame, period: &str) -> Result<DataFrame> {
    let out = activities
        .clone()
        .lazy()
        .filter(col("type").eq(lit("running")).or(col("type").eq(lit("trail_running"))))
        .group_by([col(period)])
        .agg([
            (col("distance_m").sum() / lit(1000.0)).alias("km"),
            (col("duration_s").sum() / lit(3600.0)).alias("hours"),
            col("id").count().alias("runs"),
            col("avg_hr").mean().alias("avg_hr"),
            col("distance_m").max().alias("longest_m"),
        ])
        .sort([period], SortMultipleOptions::default())
        .collect()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsert_nahradi_radek_podle_klice() {
        let dir = std::env::temp_dir().join(format!("runlab-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.parquet");
        upsert(&path, df!("id" => [1i64, 2], "v" => ["a", "b"]).unwrap(), "id").unwrap();
        let merged = upsert(&path, df!("id" => [2i64, 3], "v" => ["B", "c"]).unwrap(), "id").unwrap();
        assert_eq!(merged.height(), 3);
        let back = read(&path).unwrap().unwrap();
        let v: Vec<_> = back.column("v").unwrap().str().unwrap().into_iter().flatten().collect();
        assert!(v.contains(&"B") && !v.contains(&"b"));
        assert!(!path.with_extension("parquet.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
