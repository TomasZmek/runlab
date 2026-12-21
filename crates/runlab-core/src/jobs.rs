//! Plánovač jobů modulů a interní události (docs/BLUEPRINT.md kap. 3).
//!
//! Job deklaruje modul (`Module::jobs`), jádro ho spouští v intervalu jen u zapnutého modulu,
//! nikdy dvakrát souběžně, a každý běh zapíše do tabulky `job_runs`.
use crate::{runtime::Runtime, schema::JOB_RUNS};
use anyhow::Result;
use chrono::{DateTime, Local};
use polars::prelude::*;
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
pub type JobFn = Arc<dyn Fn(Arc<Runtime>) -> BoxFuture<Result<JobOutcome>> + Send + Sync>;

/// Výsledek jednoho běhu jobu.
#[derive(Debug, Default)]
pub struct JobOutcome {
    pub records: i64,
    pub message: String,
}

#[derive(Clone)]
pub struct JobSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub interval: Duration,
    pub run: JobFn,
}

impl JobSpec {
    pub fn new<F, Fut>(id: &'static str, label: &'static str, interval: Duration, f: F) -> Self
    where
        F: Fn(Arc<Runtime>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<JobOutcome>> + Send + 'static,
    {
        JobSpec { id, label, interval, run: Arc::new(move |rt| Box::pin(f(rt))) }
    }
}

/// Interní událost. Jádro jen doručuje, reagují moduly (`Module::on_event`).
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    ActivitiesImported { source: String, count: usize },
    HealthUpdated { source: String, count: usize },
    PlanChanged { source: String },
    WorkoutStatusChanged { workout_id: String },
}

/// Stav plánovače v paměti: co právě běží a kdy co naposledy začalo.
#[derive(Default)]
pub struct Scheduler {
    running: Mutex<HashSet<(String, String)>>,
    last_start: Mutex<HashMap<(String, String), DateTime<Local>>>,
}

#[derive(Debug, PartialEq)]
pub enum RunResult {
    Ok(JobOutcome),
    Failed(String),
    /// Job už běží nebo modul není zapnutý.
    Skipped,
}

impl PartialEq for JobOutcome {
    fn eq(&self, o: &Self) -> bool {
        self.records == o.records && self.message == o.message
    }
}

impl Scheduler {
    pub fn last_start(&self, module: &str, job: &str) -> Option<DateTime<Local>> {
        self.last_start.lock().unwrap().get(&(module.into(), job.into())).copied()
    }

    pub fn is_running(&self, module: &str, job: &str) -> bool {
        self.running.lock().unwrap().contains(&(module.into(), job.into()))
    }

    fn due(&self, module: &str, job: &JobSpec, now: DateTime<Local>) -> bool {
        match self.last_start(module, job.id) {
            None => true,
            Some(t) => (now - t).to_std().unwrap_or_default() >= job.interval,
        }
    }
}

/// Spustí jeden job, pokud modul je zapnutý a job neběží; výsledek zapíše do `job_runs`.
pub async fn run_job(rt: &Arc<Runtime>, module: &str, job: &str) -> RunResult {
    if !rt.is_enabled(module) {
        return RunResult::Skipped;
    }
    let Some(spec) = rt.jobs_of(module).into_iter().find(|j| j.id == job) else {
        return RunResult::Skipped;
    };
    let key = (module.to_string(), job.to_string());
    if !rt.scheduler().running.lock().unwrap().insert(key.clone()) {
        return RunResult::Skipped;
    }
    // Uvolní příznak „běží“ i při panice jobu.
    struct Running<'a>(&'a Scheduler, (String, String));
    impl Drop for Running<'_> {
        fn drop(&mut self) {
            self.0.running.lock().unwrap().remove(&self.1);
        }
    }
    let guard = Running(rt.scheduler(), key.clone());
    let started = Local::now();
    rt.scheduler().last_start.lock().unwrap().insert(key, started);
    let result = (spec.run)(rt.clone()).await;
    drop(guard);
    let (res, records, message) = match &result {
        Ok(o) => ("ok", o.records, o.message.clone()),
        Err(e) => ("chyba", 0, format!("{e:#}")),
    };
    if let Err(e) = record(rt, module, job, started, res, records, &message) {
        eprintln!("job_runs: zápis selhal: {e:#}");
    }
    match result {
        Ok(o) => RunResult::Ok(o),
        Err(e) => RunResult::Failed(format!("{e:#}")),
    }
}

fn record(rt: &Runtime, module: &str, job: &str, started: DateTime<Local>, result: &str, records: i64, message: &str) -> Result<()> {
    let fmt = "%Y-%m-%d %H:%M:%S";
    let id = format!("{}-{module}-{job}", started.format("%Y%m%d%H%M%S%3f"));
    rt.store.upsert(
        &JOB_RUNS,
        df!(
            "id" => [id],
            "module" => [module],
            "job" => [job],
            "started_at" => [started.format(fmt).to_string()],
            "finished_at" => [Local::now().format(fmt).to_string()],
            "result" => [result],
            "records" => [records],
            "message" => [message],
        )?,
    )?;
    Ok(())
}

/// Spustí všechny joby zapnutých modulů hned (tlačítko Synchronizovat). Vrací (modul, job, výsledek).
pub async fn run_all(rt: &Arc<Runtime>) -> Vec<(String, String, RunResult)> {
    let mut out = vec![];
    for m in rt.enabled() {
        let id = m.manifest().id;
        for j in m.jobs() {
            out.push((id.to_string(), j.id.to_string(), run_job(rt, id, j.id).await));
        }
    }
    out
}

/// Jeden průchod plánovače: spustí na pozadí joby, kterým uplynul interval.
pub fn tick(rt: &Arc<Runtime>) {
    let now = Local::now();
    for m in rt.enabled() {
        let id = m.manifest().id;
        for j in m.jobs() {
            if rt.scheduler().due(id, &j, now) && !rt.scheduler().is_running(id, j.id) {
                let (rt, id, job) = (rt.clone(), id.to_string(), j.id);
                tokio::spawn(async move {
                    run_job(&rt, &id, job).await;
                });
            }
        }
    }
}

/// Smyčka plánovače a doručování událostí; volá se jednou při startu aplikace.
pub fn start(rt: &Arc<Runtime>) {
    let tick_rt = rt.clone();
    tokio::spawn(async move {
        loop {
            tick(&tick_rt);
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    });
    let ev_rt = rt.clone();
    let mut rx = rt.subscribe();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(e) => {
                    for m in ev_rt.enabled() {
                        m.on_event(&ev_rt, &e).await;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    eprintln!("události: zahozeno {n} (pomalé zpracování)");
                }
                Err(_) => break,
            }
        }
    });
}

/// Poslední běhy jobů, nejnovější první.
pub fn recent_runs(rt: &Runtime, limit: u32) -> Result<Option<DataFrame>> {
    Ok(match rt.store.read(&JOB_RUNS)? {
        Some(df) => {
            Some(df.lazy().sort(["started_at"], SortMultipleOptions::default().with_order_descending(true)).limit(limit).collect()?)
        }
        None => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        module::{Capability, Manifest, Module},
        store::{tests::TempDir, Store},
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Notify;

    static JOBS: Manifest = Manifest {
        id: "jobs",
        name: "Joby",
        description: "jen pro testy",
        version: 1,
        capabilities: &[Capability::ActivitySource],
        config: &[],
        permissions: &[],
        nav: &[],
        default_enabled: true,
    };

    #[derive(Default)]
    struct JobsModule {
        runs: Arc<AtomicUsize>,
        gate: Arc<Notify>,
        events: Arc<Mutex<Vec<Event>>>,
    }

    impl Module for JobsModule {
        fn manifest(&self) -> &'static Manifest {
            &JOBS
        }
        fn jobs(&self) -> Vec<JobSpec> {
            let runs = self.runs.clone();
            let gate = self.gate.clone();
            vec![
                JobSpec::new("ok", "Projde", Duration::from_secs(60), move |_| {
                    let runs = runs.clone();
                    async move {
                        runs.fetch_add(1, Ordering::SeqCst);
                        Ok(JobOutcome { records: 3, message: "hotovo".into() })
                    }
                }),
                JobSpec::new("chyba", "Selže", Duration::from_secs(60), |_| async { anyhow::bail!("most neodpovídá") }),
                JobSpec::new("pomaly", "Čeká", Duration::from_secs(60), move |_| {
                    let gate = gate.clone();
                    async move {
                        gate.notified().await;
                        Ok(JobOutcome::default())
                    }
                }),
            ]
        }
        fn on_event(&self, _rt: &Arc<Runtime>, event: &Event) -> BoxFuture<()> {
            let (events, event) = (self.events.clone(), event.clone());
            Box::pin(async move { events.lock().unwrap().push(event) })
        }
    }

    fn runtime(dir: &TempDir, m: Arc<JobsModule>) -> Arc<Runtime> {
        Runtime::with_env(Store::open(&dir.0).unwrap(), vec![m], Box::new(|_| None)).unwrap()
    }

    #[tokio::test]
    async fn beh_se_zapise_do_job_runs() {
        let dir = TempDir::new("jobs-record");
        let m = Arc::new(JobsModule::default());
        let rt = runtime(&dir, m.clone());
        assert_eq!(run_job(&rt, "jobs", "ok").await, RunResult::Ok(JobOutcome { records: 3, message: "hotovo".into() }));
        assert!(matches!(run_job(&rt, "jobs", "chyba").await, RunResult::Failed(e) if e.contains("most neodpovídá")));
        assert_eq!(run_job(&rt, "jobs", "neexistuje").await, RunResult::Skipped);
        let df = recent_runs(&rt, 10).unwrap().unwrap();
        assert_eq!(df.height(), 2);
        let mut res = crate::web::col_str(&df, "result");
        res.sort();
        assert_eq!(res, ["chyba", "ok"]);
        assert!(rt.scheduler().last_start("jobs", "ok").is_some());
    }

    #[tokio::test]
    async fn vypnuty_modul_job_nespusti() {
        let dir = TempDir::new("jobs-off");
        let m = Arc::new(JobsModule::default());
        let rt = runtime(&dir, m.clone());
        rt.set_enabled("jobs", false).unwrap();
        assert_eq!(run_job(&rt, "jobs", "ok").await, RunResult::Skipped);
        tick(&rt);
        tokio::task::yield_now().await;
        assert_eq!(m.runs.load(Ordering::SeqCst), 0);
        assert!(recent_runs(&rt, 10).unwrap().is_none());
    }

    #[tokio::test]
    async fn job_nebezi_dvakrat_soubezne() {
        let dir = TempDir::new("jobs-once");
        let m = Arc::new(JobsModule::default());
        let rt = runtime(&dir, m.clone());
        let first = tokio::spawn({
            let rt = rt.clone();
            async move { run_job(&rt, "jobs", "pomaly").await }
        });
        while !rt.scheduler().is_running("jobs", "pomaly") {
            tokio::task::yield_now().await;
        }
        assert_eq!(run_job(&rt, "jobs", "pomaly").await, RunResult::Skipped);
        m.gate.notify_one();
        assert!(matches!(first.await.unwrap(), RunResult::Ok(_)));
        assert!(!rt.scheduler().is_running("jobs", "pomaly"));
    }

    #[tokio::test]
    async fn tick_spousti_jen_splatne() {
        let dir = TempDir::new("jobs-tick");
        let m = Arc::new(JobsModule::default());
        let rt = runtime(&dir, m.clone());
        tick(&rt);
        for _ in 0..100 {
            if m.runs.load(Ordering::SeqCst) == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(m.runs.load(Ordering::SeqCst), 1);
        tick(&rt); // interval ještě neuplynul
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(m.runs.load(Ordering::SeqCst), 1);
        m.gate.notify_one();
    }

    #[tokio::test]
    async fn udalost_dojde_zapnutym_modulum() {
        let dir = TempDir::new("jobs-events");
        let m = Arc::new(JobsModule::default());
        let rt = runtime(&dir, m.clone());
        rt.set_enabled("jobs", false).unwrap(); // ať tick nespouští joby
        start(&rt);
        rt.publish(Event::PlanChanged { source: "x".into() });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(m.events.lock().unwrap().is_empty());
        rt.set_enabled("jobs", true).unwrap();
        let e = Event::ActivitiesImported { source: "garmin-bridge".into(), count: 2 };
        rt.publish(e.clone());
        for _ in 0..100 {
            if !m.events.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(*m.events.lock().unwrap(), vec![e]);
    }
}
