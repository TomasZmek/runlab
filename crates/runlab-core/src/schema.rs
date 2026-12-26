//! Kanonický datový model (docs/BLUEPRINT.md kap. 5). Tabulky vlastní jádro, moduly do nich jen
//! zapisují se svým `source` a schéma nemění.
//!
//! Datumy jsou text `YYYY-MM-DD`, časy text `YYYY-MM-DD HH:MM:SS` v místním čase sportovce.
use polars::prelude::DataType;

/// Sportovec, kterému patří data. Zatím jediný; sloupec existuje kvůli budoucím účtům (kap. 6.1).
pub const DEFAULT_ATHLETE: i64 = 1;

/// Zdroj pro ručně zadaná data.
pub const SOURCE_MANUAL: &str = "manual";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Int,
    Float,
}

impl Kind {
    pub fn dtype(self) -> DataType {
        match self {
            Kind::Text => DataType::String,
            Kind::Int => DataType::Int64,
            Kind::Float => DataType::Float64,
        }
    }
}

#[derive(Debug)]
pub struct Column {
    pub name: &'static str,
    pub kind: Kind,
}

#[derive(Debug)]
pub struct Table {
    /// Jméno souboru bez přípony.
    pub name: &'static str,
    /// Verze schématu; při změně sloupců zvýšit a doplnit migraci v `migrate.rs`.
    pub version: u32,
    /// Sloupce, které tvoří klíč pro upsert (nesmí být null).
    pub key: &'static [&'static str],
    pub columns: &'static [Column],
}

impl Table {
    pub fn column(&self, name: &str) -> Option<&Column> {
        self.columns.iter().find(|c| c.name == name)
    }
}

const fn t(name: &'static str) -> Column {
    Column { name, kind: Kind::Text }
}
const fn i(name: &'static str) -> Column {
    Column { name, kind: Kind::Int }
}
const fn f(name: &'static str) -> Column {
    Column { name, kind: Kind::Float }
}

/// Aktivita. `id` = `{source}:{external_id}`, takže dva zdroje se nepřepisují.
pub static ACTIVITIES: Table = Table {
    name: "activities",
    version: 1,
    key: &["athlete_id", "id"],
    columns: &[
        t("id"),
        i("athlete_id"),
        t("source"),
        t("external_id"),
        t("start"),
        t("date"),
        t("week"),
        t("month"),
        t("name"),
        t("type"),
        f("distance_m"),
        f("duration_s"),
        f("avg_hr"),
        f("max_hr"),
        f("elevation_m"),
        f("kcal"),
        f("avg_speed"),
        f("aerobic_te"),
        // VO2max odhadnutý hodinkami u aktivity (Garmin `vO2MaxValue`); přidáno pro modul progress (#24)
        f("vo2max"),
    ],
};

/// Kola aktivity. Verze 2 přidala `intensity` (typ úseku z hodinek: `WARMUP`, `INTERVAL`, `ACTIVE`,
/// `RECOVERY`, `REST`, `COOLDOWN`; starší kola ho nemají) a `avg_cadence` (kroky za minutu) (#158).
pub static ACTIVITY_LAPS: Table = Table {
    name: "activity_laps",
    version: 2,
    key: &["athlete_id", "activity_id", "lap"],
    columns: &[
        i("athlete_id"),
        t("activity_id"),
        i("lap"),
        f("start_offset_s"),
        f("distance_m"),
        f("duration_s"),
        f("avg_hr"),
        f("max_hr"),
        f("avg_speed"),
        f("elevation_m"),
        t("intensity"),
        f("avg_cadence"),
    ],
};

/// Časová řada aktivity. Neukládá se jako jedna tabulka, ale po aktivitách do
/// `activity_streams/{id}.parquet` (viz `Store::write_stream`), proto není v `TABLES`.
/// `t` = sekundy od začátku, `speed` v m/s, `distance_m` kumulativně.
pub static ACTIVITY_STREAMS: Table = Table {
    name: "activity_streams",
    version: 1,
    key: &["athlete_id", "activity_id", "t"],
    columns: &[
        i("athlete_id"),
        t("activity_id"),
        f("t"),
        f("hr"),
        f("speed"),
        f("elevation"),
        f("cadence"),
        f("distance_m"),
        f("lat"),
        f("lon"),
    ],
};

/// Denní zdraví. Každý zdroj má vlastní řádek, pohled si vybere podle pořadí důvěry.
pub static HEALTH_DAILY: Table = Table {
    name: "health_daily",
    version: 1,
    key: &["athlete_id", "source", "date"],
    columns: &[
        i("athlete_id"),
        t("source"),
        t("date"),
        f("hrv_avg"),
        f("rhr"),
        f("sleep_s"),
        f("sleep_score"),
        f("readiness"),
        f("bb_max"),
        f("bb_min"),
    ],
};

/// Položka plánu. `status`: planned | modified | done | skipped.
pub static PLAN_ENTRIES: Table = Table {
    name: "plan_entries",
    version: 1,
    key: &["athlete_id", "id"],
    columns: &[
        t("id"),
        i("athlete_id"),
        t("source"),
        t("external_id"),
        t("date"),
        t("text"),
        t("status"),
        f("rpe"),
        t("feeling"),
        t("activity_id"),
    ],
};

/// Strukturovaný trénink; kroky jako JSON (formát doplní modul převodníku).
/// Strukturovaný trénink k položce plánu (#29): `steps_json` = kroky (`workout::Step`), `status`
/// `ok` | `review` (nejde převést, důvod v `reason`), `plan_hash` = otisk textu plánu a verze převodu.
/// Verze 2 přidala `date`, `status`, `reason` a `plan_hash`.
pub static WORKOUTS: Table = Table {
    name: "workouts",
    version: 2,
    key: &["athlete_id", "id"],
    columns: &[
        t("id"),
        i("athlete_id"),
        t("source"),
        t("plan_entry_id"),
        t("name"),
        t("steps_json"),
        t("date"),
        t("status"),
        t("reason"),
        t("plan_hash"),
    ],
};

/// Kde je trénink (např. kalendář Garminu). `state`: pending | sent | failed | scheduled.
/// `scheduled` = trénink naplánovaný v kalendáři Garminu (načtený z mostu, i když ho tam poslal
/// někdo jiný, např. n8n); `workout_id` je pak `garmin-cal:<id naplánování>`, `external_id` id tréninku.
/// Verze 2 přidala `name` a `sport` (starší soubor je doplní prázdné).
pub static WORKOUT_STATUS: Table = Table {
    name: "workout_status",
    version: 2,
    key: &["athlete_id", "workout_id", "target"],
    columns: &[
        i("athlete_id"),
        t("workout_id"),
        t("target"),
        t("external_id"),
        t("date"),
        t("state"),
        t("sent_at"),
        t("error"),
        t("name"),
        t("sport"),
    ],
};

pub static RACES: Table = Table {
    name: "races",
    version: 1,
    key: &["athlete_id", "id"],
    columns: &[
        t("id"),
        i("athlete_id"),
        t("source"),
        t("external_id"),
        t("date"),
        t("name"),
        f("distance_m"),
        f("goal_time_s"),
        t("note"),
    ],
};

/// Blokace v kalendáři. `kind`: vacation | travel | illness | other.
pub static CALENDAR_BLOCKS: Table = Table {
    name: "calendar_blocks",
    version: 1,
    key: &["athlete_id", "id"],
    columns: &[
        t("id"),
        i("athlete_id"),
        t("source"),
        t("external_id"),
        t("start_date"),
        t("end_date"),
        t("kind"),
        t("note"),
    ],
};

/// Profil s historií: tepové zóny, tréninková tempa, PB, cíle… Hodnota jako JSON.
pub static PROFILE: Table = Table {
    name: "profile",
    version: 1,
    key: &["athlete_id", "source", "key", "valid_from"],
    columns: &[
        i("athlete_id"),
        t("source"),
        t("key"),
        t("valid_from"),
        t("value_json"),
    ],
};

/// Měření složení těla (bioimpedance), jedno za den a zdroj. Hmotnosti v kg.
pub static BODY_COMPOSITION: Table = Table {
    name: "body_composition",
    version: 1,
    key: &["athlete_id", "id"],
    columns: &[
        t("id"),
        i("athlete_id"),
        t("source"),
        t("date"),
        f("weight_kg"),
        f("height_cm"),
        f("bmi"),
        f("body_fat_pct"),
        f("fat_mass_kg"),
        f("lean_mass_kg"),
        f("muscle_mass_kg"),
        f("water_kg"),
        f("protein_kg"),
        f("minerals_kg"),
        f("visceral_level"),
        f("visceral_area_cm2"),
        f("waist_cm"),
        f("whr"),
        f("bmr_kcal"),
        f("tee_kcal"),
        f("body_age"),
        f("impedance"),
        t("note"),
    ],
};

pub static EXPENSES: Table = Table {
    name: "expenses",
    version: 1,
    key: &["athlete_id", "id"],
    columns: &[
        t("id"),
        i("athlete_id"),
        t("source"),
        t("external_id"),
        t("date"),
        t("category"),
        f("amount"),
        t("currency"),
        t("note"),
    ],
};

/// Historie běhů jobů (plánovač, #9). Nepatří sportovci.
pub static JOB_RUNS: Table = Table {
    name: "job_runs",
    version: 1,
    key: &["id"],
    columns: &[
        t("id"),
        t("module"),
        t("job"),
        t("started_at"),
        t("finished_at"),
        t("result"),
        i("records"),
        t("message"),
    ],
};

pub static TABLES: &[&Table] = &[
    &ACTIVITIES,
    &ACTIVITY_LAPS,
    &HEALTH_DAILY,
    &PLAN_ENTRIES,
    &WORKOUTS,
    &WORKOUT_STATUS,
    &RACES,
    &CALENDAR_BLOCKS,
    &PROFILE,
    &EXPENSES,
    &BODY_COMPOSITION,
    &JOB_RUNS,
];

/// Kanonické id záznamu ze zdroje.
pub fn record_id(source: &str, external_id: &str) -> String {
    format!("{source}:{external_id}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn klice_existuji_a_jmena_jsou_unikatni() {
        let mut names = HashSet::new();
        for t in TABLES.iter().chain([&&ACTIVITY_STREAMS]) {
            assert!(names.insert(t.name), "duplicitní tabulka {}", t.name);
            let mut cols = HashSet::new();
            for c in t.columns {
                assert!(cols.insert(c.name), "duplicitní sloupec {}.{}", t.name, c.name);
            }
            for k in t.key {
                assert!(t.column(k).is_some(), "klíč {}.{} není sloupec", t.name, k);
            }
        }
    }

    #[test]
    fn datove_tabulky_maji_athlete_id() {
        for t in TABLES.iter().filter(|t| t.name != "job_runs") {
            assert!(t.key.contains(&"athlete_id"), "{} nemá athlete_id v klíči", t.name);
        }
    }
}
