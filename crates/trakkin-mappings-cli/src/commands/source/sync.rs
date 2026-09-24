use anyhow::{Context, Result};
use indicatif::{ProgressBar, ProgressStyle};
use serde_json::{Value, json};
use trakkin_mappings_source::{Phase, Report, SyncOptions, registry::SourceDefinition};

use super::PostgresStore;

struct SyncProgress {
    bar: ProgressBar,
}

pub(super) fn run(url: &str, source: &SourceDefinition, options: SyncOptions) -> Result<Value> {
    let namespace = source.namespace;
    let domains = source.domains;
    let mut storage = PostgresStore::connect(url, namespace, domains)?;
    let progress = SyncProgress::new(namespace);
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
    let elapsed_seconds = run.completed_at.saturating_sub(run.started_at).max(0);
    let discovered_per_second =
        (elapsed_seconds > 0).then(|| run.report.discovered as f64 / elapsed_seconds as f64);
    Ok(json!({
        "source": namespace,
        "elapsed_seconds": elapsed_seconds,
        "discovered_per_second": discovered_per_second,
        "domains": domains,
        "revision": storage.revision()?,
        "run": run,
    }))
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
