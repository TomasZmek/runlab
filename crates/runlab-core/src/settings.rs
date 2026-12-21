//! Nastavení měnitelná z webu: zapnuté moduly, jejich netajná konfigurace, pořadí důvěry zdrojů.
//! Ukládá se do `data/settings.json`. Tajné hodnoty sem nikdy nepatří (jen env).
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    #[serde(default)]
    pub modules: BTreeMap<String, ModuleSettings>,
    /// Pořadí důvěry zdrojů (id modulů, `manual`) pro párování duplicit. Prázdné = výchozí.
    #[serde(default)]
    pub trust: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ModuleSettings {
    pub enabled: bool,
    #[serde(default)]
    pub config: BTreeMap<String, String>,
}

impl Settings {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Settings::default());
        }
        let raw = std::fs::read_to_string(path)?;
        serde_json::from_str(&raw).with_context(|| format!("{} není platné nastavení", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}
