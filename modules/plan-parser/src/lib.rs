//! Modul `plan-parser` (#29): převádí běžecké položky plánu na strukturované tréninky bez LLM.
//!
//! Čte kanonickou tabulku `plan_entries` (od týdne zpět dál), každou běžeckou položku převede
//! (`parse::parse`) a výsledek zapíše do `workouts` se zdrojem `plan-parser`: kroky, nebo stav
//! `review` s důvodem, proč to nejde převést. Kalendář ukazuje náhled kroků, odeslání do hodinek
//! dělá modul `garmin-bridge` (#106). Převod běží po změně plánu a jednou za hodinu.
pub mod parse;

use anyhow::Result;
use chrono::{Duration, Local, NaiveDate};
use polars::prelude::*;
use runlab_core::{
    jobs::{self, BoxFuture, Event, JobOutcome, JobSpec},
    module::{Capability, Manifest, Module},
    runtime::Runtime,
    schema::{record_id, DEFAULT_ATHLETE, PLAN_ENTRIES, WORKOUTS},
    watch_api::kind,
    web::col_str,
};
use std::sync::Arc;

pub const ID: &str = "plan-parser";
/// Verze převodu: při změně pravidel se změní otisk a odeslané tréninky se přepíšou.
pub const VERSION: &str = "1";
/// Kolik dní zpět se plán převádí (starší tréninky zůstávají, jak byly).
const BACK_DAYS: i64 = 7;

static MANIFEST: Manifest = Manifest {
    id: ID,
    name: "Převod plánu",
    description: "Převádí běžecké zápisy trenérky (R2km, 6x1km (@5:45) s p-2min, fartlek…) na tréninky s kroky a tempem, bez AI. Co nejde převést jednoznačně, označí ke kontrole.",
    version: 1,
    capabilities: &[Capability::PlanTransformer],
    config: &[],
    permissions: &[],
    nav: &[],
    default_enabled: true,
};

pub struct PlanParser;

/// Otisk textu plánu a verze převodu (FNV-1a), podle něj se pozná změna.
pub fn plan_hash(text: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in format!("{VERSION}|{text}").bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// Převede plán od `from` dál a nahradí tím tréninky modulu v tomto okně.
pub fn convert(rt: &Runtime, from: NaiveDate) -> Result<(usize, usize)> {
    let Some(df) = rt.store.read(&PLAN_ENTRIES)? else { return Ok((0, 0)) };
    let (ids, dates, texts) = (col_str(&df, "id"), col_str(&df, "date"), col_str(&df, "text"));
    let from_s = from.to_string();
    let (mut w_id, mut w_plan, mut w_date, mut w_name, mut w_steps, mut w_status, mut w_reason, mut w_hash) =
        (vec![], vec![], vec![], vec![], vec![], vec![], vec![], vec![]);
    let (mut ok, mut review) = (0, 0);
    for i in 0..df.height() {
        if dates[i] < from_s || texts[i].trim().is_empty() || kind(&texts[i]) != "Běh" {
            continue;
        }
        let (name, steps, status, reason) = match parse::parse(&texts[i]) {
            Ok(p) => {
                ok += 1;
                (p.workout.name, serde_json::to_string(&p.workout.steps)?, "ok", String::new())
            }
            Err(e) => {
                review += 1;
                (String::new(), "[]".to_string(), "review", e)
            }
        };
        w_id.push(record_id(ID, &ids[i]));
        w_plan.push(ids[i].clone());
        w_date.push(dates[i].clone());
        w_name.push(name);
        w_steps.push(steps);
        w_status.push(status.to_string());
        w_reason.push(reason);
        w_hash.push(plan_hash(&texts[i]));
    }
    let n = w_id.len();
    let new = df!(
        "id" => w_id, "athlete_id" => vec![DEFAULT_ATHLETE; n], "source" => vec![ID; n], "plan_entry_id" => w_plan,
        "name" => w_name, "steps_json" => w_steps, "date" => w_date, "status" => w_status, "reason" => w_reason, "plan_hash" => w_hash
    )?;
    rt.store.replace(&WORKOUTS, col("source").eq(lit(ID)).and(col("date").gt_eq(lit(from_s))), new)?;
    Ok((ok, review))
}

async fn job(rt: Arc<Runtime>) -> Result<JobOutcome> {
    let from = Local::now().date_naive() - Duration::days(BACK_DAYS);
    let (ok, review) = convert(&rt, from)?;
    Ok(JobOutcome { records: (ok + review) as i64, message: format!("převedeno {ok}, ke kontrole {review}") })
}

impl Module for PlanParser {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn jobs(&self) -> Vec<JobSpec> {
        vec![JobSpec::new("prevod", "Převod plánu na tréninky", std::time::Duration::from_secs(3600), job)]
    }

    fn on_event(&self, rt: &Arc<Runtime>, event: &Event) -> BoxFuture<()> {
        let changed = matches!(event, Event::PlanChanged { .. });
        let rt = rt.clone();
        Box::pin(async move {
            if changed {
                jobs::run_job(&rt, ID, "prevod").await;
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runlab_core::{store::Store, workout::Step};

    #[test]
    fn prevod_planu() {
        let dir = std::env::temp_dir().join(format!("runlab-plan-parser-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rt = Runtime::with_env(Store::open(&dir).unwrap(), vec![Arc::new(PlanParser)], Box::new(|_| None)).unwrap();
        let plan = df!(
            "id" => ["sheet:2030-01-01", "sheet:2030-01-02", "sheet:2030-01-03", "sheet:2029-12-01"],
            "athlete_id" => [1i64; 4], "source" => ["sheet"; 4],
            "external_id" => ["2030-01-01", "2030-01-02", "2030-01-03", "2029-12-01"],
            "date" => ["2030-01-01", "2030-01-02", "2030-01-03", "2029-12-01"],
            "text" => ["R2km, intervaly: 6x1km (@5:45) s p-2min, V2km", "Osobní trénink (video)", "Veslo 30 min + posilování", "Volný běh 10km"],
            "status" => ["planned"; 4]
        )
        .unwrap();
        rt.store.upsert(&PLAN_ENTRIES, plan).unwrap();
        let from = NaiveDate::from_ymd_opt(2029, 12, 31).unwrap();
        assert_eq!(convert(&rt, from).unwrap(), (1, 1), "veslo se nepřevádí, prosinec je mimo okno");
        let w = rt.store.read(&WORKOUTS).unwrap().unwrap();
        assert_eq!(col_str(&w, "plan_entry_id"), ["sheet:2030-01-01", "sheet:2030-01-02"]);
        assert_eq!(col_str(&w, "status"), ["ok", "review"]);
        let steps: Vec<Step> = serde_json::from_str(&col_str(&w, "steps_json")[0]).unwrap();
        assert_eq!(steps.len(), 3);
        assert!(col_str(&w, "reason")[1].contains("nejde převést"));
        // opakovaný převod nic nezdvojí, otisk se mění s textem
        convert(&rt, from).unwrap();
        assert_eq!(rt.store.read(&WORKOUTS).unwrap().unwrap().height(), 2);
        assert_ne!(plan_hash("a"), plan_hash("b"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
