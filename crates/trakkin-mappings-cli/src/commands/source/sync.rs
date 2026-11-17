use std::{
    num::NonZeroUsize,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use serde_json::{Value, json};
use trakkin_mappings_source::{
    Phase, Report, SyncOptions, parallel_map,
    registry::{CatalogueOwner, SourceDefinition, registered},
    storage::NativeIndexer,
};

use super::{PostgresStore, Progress, write_json};

struct SyncProgress {
    bar: ProgressBar,
    tracker: Progress,
    source: String,
}

pub(in crate::commands) fn run(
    url: &str,
    selected: Option<&SourceDefinition>,
    domain: Option<&str>,
    options: SyncOptions,
    workers: NonZeroUsize,
    tracker: &Progress,
) -> Result<Value> {
    let sources = selected.map_or(registered(), std::slice::from_ref);
    let bars = MultiProgress::new();
    let mut results = parallel_map(sources, workers.get(), |source| {
        let namespace = source.namespace;
        let result = catalogues(url, source, domain, options, &bars, tracker);
        if let Err(error) = &result {
            bars.suspend(|| eprintln!("Synchronizing {namespace} failed: {error:#}"));
        }
        Ok((namespace, result))
    })?;
    if selected.is_some() {
        return results.pop().expect("selected source").1;
    }
    let mut runs = Vec::new();
    let mut failed = Vec::new();
    for (namespace, result) in results {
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

fn catalogues(
    url: &str,
    source: &SourceDefinition,
    domain: Option<&str>,
    options: SyncOptions,
    bars: &MultiProgress,
    tracker: &Progress,
) -> Result<Value> {
    let owners = match domain {
        Some(root) => vec![source.select(root)?],
        None => source
            .catalogues
            .iter()
            .map(|catalogue| source.select(catalogue.root))
            .collect::<Result<_>>()?,
    };
    let mut runs = owners
        .into_iter()
        .map(|owner| synchronize(url, owner, options, bars, tracker))
        .collect::<Result<Vec<_>>>()?;
    if runs.len() == 1 {
        return Ok(runs.remove(0));
    }
    Ok(json!({"source": source.namespace, "catalogues": runs}))
}

fn synchronize(
    url: &str,
    owner: CatalogueOwner<'_>,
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
        let run = owner
            .open()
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
    if !run.report.feed_gaps.is_empty() {
        let label = format!("{namespace} ({})", catalogue.root);
        let warning = run.report.feed_gaps.join("\n");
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
