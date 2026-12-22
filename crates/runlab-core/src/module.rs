//! Rozhraní modulu (docs/BLUEPRINT.md kap. 4). Jádro zná jen tento trait, ne konkrétní moduly.
use crate::{
    jobs::{BoxFuture, Event, JobSpec},
    runtime::Runtime,
};
use axum::Router;
use std::{collections::BTreeMap, fmt, sync::Arc};

/// Co modul umí. Jádro podle schopností skládá aplikaci, ne podle jmen modulů.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    ActivitySource,
    HealthSource,
    PlanSource,
    WorkoutTarget,
    PlanTransformer,
    Mirror,
    View,
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Capability::ActivitySource => "aktivity",
            Capability::HealthSource => "zdraví",
            Capability::PlanSource => "plán",
            Capability::WorkoutTarget => "zápis tréninků",
            Capability::PlanTransformer => "převod plánu",
            Capability::Mirror => "zrcadlo",
            Capability::View => "pohled",
        };
        f.write_str(s)
    }
}

/// Položka konfigurace modulu.
#[derive(Debug)]
pub struct ConfigField {
    pub key: &'static str,
    pub label: &'static str,
    /// Proměnná prostředí. U tajné hodnoty jediný zdroj, u netajné záloha za nastavením z webu.
    pub env: &'static str,
    pub secret: bool,
    pub required: bool,
    pub default: Option<&'static str>,
}

/// Položka menu; `path` je relativní k `/m/<id>`.
#[derive(Debug)]
pub struct NavEntry {
    pub label: &'static str,
    pub path: &'static str,
}

#[derive(Debug)]
pub struct Manifest {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub version: u32,
    pub capabilities: &'static [Capability],
    pub config: &'static [ConfigField],
    /// Oprávnění, která modul zavádí (kontrola přijde s řízením přístupu, #12).
    pub permissions: &'static [&'static str],
    pub nav: &'static [NavEntry],
    /// Zapnout při prvním spuštění, pokud o něm nastavení ještě nic neví.
    pub default_enabled: bool,
}

/// Konfigurace modulu po složení z nastavení, env a výchozích hodnot.
#[derive(Clone, Debug, Default)]
pub struct ModuleConfig {
    values: BTreeMap<&'static str, String>,
}

impl ModuleConfig {
    pub fn resolve(manifest: &Manifest, stored: Option<&BTreeMap<String, String>>, env: &dyn Fn(&str) -> Option<String>) -> Self {
        let mut values = BTreeMap::new();
        for f in manifest.config {
            let v = if f.secret {
                env(f.env)
            } else {
                stored
                    .and_then(|s| s.get(f.key).cloned())
                    .filter(|v| !v.is_empty())
                    .or_else(|| env(f.env))
                    .or_else(|| f.default.map(String::from))
            };
            if let Some(v) = v.filter(|v| !v.is_empty()) {
                values.insert(f.key, v);
            }
        }
        ModuleConfig { values }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    pub fn is_set(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }

    /// Chybějící povinné položky (pro zobrazení a kontrolu při zapnutí).
    pub fn missing(&self, manifest: &Manifest) -> Vec<&'static str> {
        manifest.config.iter().filter(|f| f.required && !self.is_set(f.key)).map(|f| f.key).collect()
    }
}

/// Widget na přehled; HTML vyrábí modul, jádro ho jen vloží.
pub struct Widget {
    pub title: String,
    pub html: String,
    /// Oprávnění potřebné k zobrazení (např. `costs:read`); `None` = každý přihlášený.
    pub permission: Option<&'static str>,
}

/// Karta s jedním číslem pro přehled webové aplikace (`GET /api/v1/prehled`).
#[derive(Clone, Debug, serde::Serialize, PartialEq)]
pub struct Card {
    /// Modul, který kartu vyrobil (doplní jádro).
    pub module: &'static str,
    pub title: String,
    /// Hlavní hodnota už naformátovaná (`1,04`, `54`, `1:50:52`).
    pub value: String,
    /// Jednotka za hodnotou (`ms`, `dní`); prázdná = žádná.
    pub unit: String,
    /// Krátký doplňující text pod hodnotou.
    pub note: String,
    /// Barva poznámky: `ok`, `warn`, `bad`, nebo prázdné (neutrální).
    pub tone: &'static str,
    /// Kam karta vede (stránka modulu); prázdné = nikam.
    pub href: String,
    /// Oprávnění potřebné k zobrazení (např. `readiness:read`).
    #[serde(skip)]
    pub permission: Option<&'static str>,
}

pub trait Module: Send + Sync + 'static {
    fn manifest(&self) -> &'static Manifest;

    /// Kontrola při zapnutí a při startu. Výchozí: všechny povinné položky jsou vyplněné.
    fn check(&self, cfg: &ModuleConfig) -> anyhow::Result<()> {
        let missing = cfg.missing(self.manifest());
        if missing.is_empty() {
            Ok(())
        } else {
            anyhow::bail!("chybí nastavení: {}", missing.join(", "))
        }
    }

    /// Routy modulu; jádro je připojí pod `/m/<id>` a u vypnutého modulu vrací 404.
    fn router(&self, _rt: Arc<Runtime>) -> Option<Router> {
        None
    }

    /// Widgety na přehled (volá se jen u zapnutého modulu).
    fn widgets(&self, _rt: &Runtime) -> Vec<Widget> {
        vec![]
    }

    /// Karty s čísly na přehled webové aplikace (volá se jen u zapnutého modulu).
    fn cards(&self, _rt: &Runtime) -> Vec<Card> {
        vec![]
    }

    /// Data modulu k detailu aktivity ve webové aplikaci (`modules.<id>` v `GET /api/v1/aktivity/{id}`);
    /// `None` = modul k aktivitě nic nemá. Volá se jen u zapnutého modulu.
    fn activity_data(&self, _rt: &Runtime, _activity_id: &str) -> Option<serde_json::Value> {
        None
    }

    /// Panely v detailu aktivity `/aktivity/{id}` (mapa, analýzy…); volá se jen u zapnutého modulu.
    /// HTML vkládá jádro tak, jak je: modul musí escapovat vše, co nepochází od něj.
    fn activity_panels(&self, _rt: &Runtime, _activity_id: &str) -> Vec<Widget> {
        vec![]
    }

    /// Periodické úlohy (sync apod.); plánovač je spouští jen u zapnutého modulu.
    fn jobs(&self) -> Vec<JobSpec> {
        vec![]
    }

    /// Reakce na interní událost (volá se jen u zapnutého modulu).
    fn on_event(&self, _rt: &Arc<Runtime>, _event: &Event) -> BoxFuture<()> {
        Box::pin(async {})
    }
}
