use std::{
    collections::VecDeque,
    num::NonZeroUsize,
    sync::{
        Mutex,
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use clap::Args;
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use serde_json::{Value, json};
use trakkin_mappings_changelog::Changelog;
use trakkin_mappings_source::{
    Phase, Report, SyncOptions,
    coordination::{Coordinator, SourceLock},
    parallel_map,
    registry::{CatalogueOwner, SourceDefinition, registered},
    storage::NativeIndexer,
};

use super::{PostgresStore, Progress, write_json};

#[derive(Args, Clone)]
pub(in crate::commands) struct Coordination {
    #[arg(
        long,
        global = true,
        env = "TRAKKIN_MAPPINGS_COORDINATION_DATABASE_URL",
        hide_env_values = true,
        value_name = "URL",
        help = "PostgreSQL database shared by runners for upstream locks. Defaults to the runner database"
    )]
    coordination_database_url: Option<String>,
}

struct SourceSync<'a> {
    index: usize,
    source: &'a SourceDefinition,
    owners: VecDeque<CatalogueOwner<'a>>,
    runs: Vec<Value>,
    retry: Option<Instant>,
}

struct SyncProgress {
    bar: ProgressBar,
    tracker: Progress,
    source: String,
}

impl Coordination {
    pub(in crate::commands) fn run(
        &self,
        url: &str,
        selected: Option<&SourceDefinition>,
        domain: Option<&str>,
        options: SyncOptions,
        workers: NonZeroUsize,
        tracker: &Progress,
    ) -> Result<Value> {
        let sources = selected.map_or(registered(), std::slice::from_ref);
        let jobs = sources
            .iter()
            .enumerate()
            .map(|(index, source)| SourceSync::new(index, source, domain))
            .collect::<Result<VecDeque<_>>>()?;
        let coordination_url = self
            .coordination_database_url
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(url);
        let coordinator = Coordinator::new(coordination_url)?;
        let pending = Mutex::new(jobs);
        let bars = MultiProgress::new();
        let mut results = parallel_map(sources, workers.get(), |_| {
            loop {
                let mut job = pending
                    .lock()
                    .expect("sync queue")
                    .pop_front()
                    .expect("pending source");
                let result = job.advance(url, &coordinator, options, &bars, tracker);
                if matches!(result, Ok(false)) {
                    pending.lock().expect("sync queue").push_back(job);
                    continue;
                }
                let namespace = job.source.namespace;
                if let Err(error) = &result {
                    bars.suspend(|| eprintln!("Synchronizing {namespace} failed: {error:#}"));
                }
                return Ok((job.index, namespace, result.map(|_| job.report())));
            }
        })?;
        results.sort_by_key(|(index, ..)| *index);
        let synced = results
            .iter()
            .map(|(index, _, result)| (&sources[*index], result.is_ok()));
        if let Err(error) = record_entries(url, synced) {
            eprintln!("Could not update the changelog: {error:#}");
        }
        if selected.is_some() {
            return results.pop().expect("selected source").2;
        }
        let mut runs = Vec::new();
        let mut failed = Vec::new();
        for (_, namespace, result) in results {
            match result {
                Ok(run) => runs.push(run),
                Err(error) => {
                    failed.push(namespace);
                    runs.push(json!({"source": namespace, "error": format!("{error:#}")}));
                }
            }
        }
        let report = json!({"sources": runs});
        if !failed.is_empty() {
            write_json(&report)?;
            bail!("Synchronization failed for {}", failed.join(", "));
        }
        Ok(report)
    }
}

impl<'a> SourceSync<'a> {
    fn new(index: usize, source: &'a SourceDefinition, domain: Option<&str>) -> Result<Self> {
        let owners = match domain {
            Some(root) => VecDeque::from([source.select(root)?]),
            None => source
                .catalogues
                .iter()
                .map(|catalogue| source.select(catalogue.root))
                .collect::<Result<_>>()?,
        };
        Ok(Self {
            index,
            source,
            owners,
            runs: Vec::new(),
            retry: None,
        })
    }

    fn advance(
        &mut self,
        url: &str,
        coordinator: &Coordinator<'_>,
        options: SyncOptions,
        bars: &MultiProgress,
        tracker: &Progress,
    ) -> Result<bool> {
        if let Some(retry) = self.retry {
            std::thread::sleep(retry.saturating_duration_since(Instant::now()));
        }
        while let Some(&owner) = self.owners.front() {
            tracker.check()?;
            let Some(lock) = coordinator.try_acquire(self.source)? else {
                tracker.source(self.source.namespace, "Waiting for upstream lock");
                if self.retry.is_none() {
                    bars.suspend(|| {
                        eprintln!(
                            "{} waiting for upstream lock {}",
                            self.source.namespace,
                            self.source.coordination_key()
                        )
                    });
                }
                self.retry = Some(Instant::now() + Duration::from_secs(2));
                return Ok(false);
            };
            self.retry = None;
            self.runs
                .push(synchronize(url, owner, lock, options, bars, tracker)?);
            self.owners.pop_front();
        }
        Ok(true)
    }

    fn report(mut self) -> Value {
        if self.runs.len() == 1 {
            return self.runs.pop().unwrap();
        }
        json!({"source": self.source.namespace, "catalogues": self.runs})
    }
}

fn synchronize(
    url: &str,
    owner: CatalogueOwner<'_>,
    lock: SourceLock<'_>,
    options: SyncOptions,
    bars: &MultiProgress,
    tracker: &Progress,
) -> Result<Value> {
    let mut storage = PostgresStore::for_catalogue(url, owner)?;
    let namespace = owner.namespace();
    let catalogue = owner.catalogue();
    let domains = catalogue.domains;
    let progress = SyncProgress::new(namespace, bars, tracker.clone());
    let (run, revision, search_current) = std::thread::scope(|scope| -> Result<_> {
        let (finished, finish) = mpsc::channel();
        let indexer = scope.spawn(trakkin_mappings_source::registry::inherit(|| {
            follow_search_index(url, namespace, finish)
        }));
        let run = lock
            .run(tracker.cancel.clone(), || {
                let mut upstream = owner.open()?;
                trakkin_mappings_source::sync(
                    &mut *upstream,
                    &mut storage,
                    options,
                    chrono::Utc::now().timestamp(),
                    |phase, report| progress.update(phase, report),
                )
            })
            .with_context(|| format!("Synchronize {namespace} ({})", domains.join(",")))?;
        let revision = storage.revision()?;
        let _ = finished.send(revision);
        let search_current = match indexer.join() {
            Ok(Ok(current)) => current,
            Ok(Err(error)) => {
                bars.suspend(|| eprintln!("Could not update search for {namespace}: {error:#}"));
                false
            }
            Err(_) => {
                bars.suspend(|| {
                    eprintln!("The search worker for {namespace} stopped unexpectedly.");
                });
                false
            }
        };
        Ok((run, revision, search_current))
    })?;
    let mut warnings = run.report.feed_gaps.clone();
    warnings.extend(
        run.report
            .failures
            .iter()
            .map(|(root, error)| format!("The next sync retries {root}: {error}")),
    );
    if !warnings.is_empty() {
        let label = format!("{namespace} ({})", catalogue.root);
        let warning = warnings.join("\n");
        bars.suspend(|| eprintln!("Warning: {label}: {warning}"));
        tracker.source(&label, warning);
    }
    if !search_current {
        bars.suspend(|| {
            eprintln!(
                "Source records are saved; search is still catching up. Resume with source index {namespace}."
            );
        });
    }
    let elapsed_seconds = run.completed_at.saturating_sub(run.started_at).max(0);
    let discovered_per_second =
        (elapsed_seconds > 0).then(|| run.report.discovered as f64 / elapsed_seconds as f64);
    Ok(json!({
        "source": namespace,
        "catalogue": catalogue.root,
        "elapsed_seconds": elapsed_seconds,
        "discovered_per_second": discovered_per_second,
        "domains": domains,
        "revision": revision,
        "run": run,
        "search_current": search_current,
    }))
}

fn record_entries<'a>(
    url: &str,
    sources: impl Iterator<Item = (&'a SourceDefinition, bool)>,
) -> Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let pool = sqlx::PgPool::connect(url).await?;
            Changelog::install(&pool).await?;
            let changelog = Changelog::new(pool);
            for (source, complete) in sources {
                changelog.record_entries(source, complete).await?;
            }
            Ok(())
        })
}

fn follow_search_index(url: &str, source: &str, finish: Receiver<i64>) -> Result<bool> {
    let mut indexer = NativeIndexer::connect(url, source)?;
    let mut delay = Duration::ZERO;
    let target = loop {
        match finish.recv_timeout(delay) {
            Ok(target) => break target,
            Err(RecvTimeoutError::Disconnected) => return Ok(false),
            Err(RecvTimeoutError::Timeout) => {}
        }
        delay = if indexer.step(None)? {
            Duration::from_millis(250)
        } else {
            Duration::from_millis(25)
        };
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if indexer.step(Some(target))? {
            return Ok(true);
        }
    }
    Ok(false)
}

impl SyncProgress {
    fn new(source: &str, bars: &MultiProgress, tracker: Progress) -> Self {
        let bar = bars.add(ProgressBar::new_spinner());
        bar.set_style(
            ProgressStyle::with_template("{spinner} {prefix} [{elapsed_precise}] {wide_msg}")
                .expect("valid progress template")
                .tick_strings(&["-", "\\", "|", "/", " "]),
        );
        bar.set_prefix(source.to_owned());
        bar.enable_steady_tick(std::time::Duration::from_millis(100));
        tracker.source(source, "Opening upstream");
        Self {
            bar,
            tracker,
            source: source.to_owned(),
        }
    }

    fn update(&self, phase: Phase, report: &Report) {
        self.tracker.source(
            &self.source,
            format!(
                "{phase}: {} discovered, {} acquired, {} changed",
                report.discovered, report.fetched, report.changed
            ),
        );
        self.bar.set_message(format!(
            "{phase} | discovered {} | acquired {} | changed {} | pending {} | requests {}",
            report.discovered, report.fetched, report.changed, report.pending_work, report.requests
        ));
    }
}

impl Drop for SyncProgress {
    fn drop(&mut self) {
        self.bar.finish_and_clear();
    }
}
