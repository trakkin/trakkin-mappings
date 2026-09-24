use std::{
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use indicatif::{ProgressBar, ProgressStyle};
use serde_json::{Value, json};
use trakkin_mappings_source::{
    Phase, Report, SyncOptions, registry::SourceDefinition, storage::NativeIndexer,
};

use super::PostgresStore;

struct SyncProgress {
    bar: ProgressBar,
}

pub(super) fn run(url: &str, source: &SourceDefinition, options: SyncOptions) -> Result<Value> {
    let namespace = source.namespace;
    let domains = source.domains;
    let mut storage = PostgresStore::connect(url, namespace, domains)?;
    let progress = SyncProgress::new(namespace);
    let (run, revision, search_current) = std::thread::scope(|scope| -> Result<_> {
        let (finished, finish) = mpsc::channel();
        let indexer = scope.spawn(trakkin_mappings_source::registry::inherit(|| {
            follow_search_index(url, namespace, finish)
        }));
        let run = (source.open)()
            .and_then(|mut upstream| {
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
                progress
                    .bar
                    .suspend(|| eprintln!("Could not update search for {namespace}: {error:#}"));
                false
            }
            Err(_) => {
                progress.bar.suspend(|| {
                    eprintln!("The search worker for {namespace} stopped unexpectedly.");
                });
                false
            }
        };
        Ok((run, revision, search_current))
    })?;
    if !search_current {
        progress.bar.suspend(|| {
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
        "elapsed_seconds": elapsed_seconds,
        "discovered_per_second": discovered_per_second,
        "domains": domains,
        "revision": revision,
        "run": run,
        "search_current": search_current,
    }))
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
    fn new(source: &str) -> Self {
        let bar = ProgressBar::new_spinner();
        bar.set_style(
            ProgressStyle::with_template("{spinner} {prefix} [{elapsed_precise}] {wide_msg}")
                .expect("valid progress template")
                .tick_strings(&["-", "\\", "|", "/", " "]),
        );
        bar.set_prefix(source.to_owned());
        bar.enable_steady_tick(std::time::Duration::from_millis(100));
        Self { bar }
    }

    fn update(&self, phase: Phase, report: &Report) {
        self.bar.set_message(format!(
            "{phase} | discovered {} | acquired {} | changed {} | requests {}",
            report.discovered, report.fetched, report.changed, report.requests
        ));
    }
}

impl Drop for SyncProgress {
    fn drop(&mut self) {
        self.bar.finish_and_clear();
    }
}
