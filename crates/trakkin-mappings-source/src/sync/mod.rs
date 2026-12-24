mod flat;
mod work;

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use self::flat::sync_flat;
use crate::{
    Content, Discovery, Mode, RequestCounter, Source,
    inventory::InventoryDiscoveryRequest,
    requests::RequestCounts,
    storage::{Batch, Commit, Entry, PostgresStore, Update},
};

const BATCH_SIZE: usize = 1000;

const ACQUISITION_VERSION: u32 = 1;

pub(crate) const CONTEXT_FIELDS: &[&str] = &[
    "source",
    "domain",
    "run_id",
    "mode",
    "run_started_at",
    "materialized_at",
    "content_changed_at",
    "acquisition_version",
];

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Report {
    pub discovered: u64,
    pub fetched: u64,
    pub changed: u64,
    pub complete: bool,
    pub feed_complete: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub feed_gaps: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub failures: BTreeMap<String, String>,
    pub pending_work: u64,
    pub requests: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub request_endpoints: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub request_reasons: BTreeMap<String, u64>,
    #[serde(default)]
    pub unchanged: u64,
    #[serde(default)]
    pub metadata_structure_changes: u64,
    #[serde(default)]
    pub supplemental_failures: u64,
    #[serde(default)]
    pub supplemental_recoveries: u64,
    #[serde(default)]
    pub verification_changes: u64,
    #[serde(default)]
    pub verification_availability_changes: u64,
    #[serde(default)]
    pub repair_changes: u64,
    pub verification_pending: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub acquisition_reasons: BTreeMap<String, ObservationCount>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ObservationCount {
    pub observed: u64,
    pub changed: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SyncOptions {
    pub full: bool,
    pub restart: bool,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub source: String,
    pub revision: i64,
    pub ingestion_schema_bytes: i64,
    pub scopes: Vec<ScopeStatus>,
}

#[derive(Debug, Serialize)]
pub struct ScopeStatus {
    pub domains: Vec<String>,
    pub initialized: bool,
    pub watermark: Option<i64>,
    pub active: Option<RunStatus>,
    pub last_run: Option<RunSummary>,
    pub captured_through: Option<i64>,
    pub pending_work: u64,
    pub verification: crate::storage::Verification,
    pub overdue_refresh_records: u64,
    pub oldest_refresh_due_at: Option<i64>,
    pub errors: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct RunStatus {
    pub id: String,
    pub mode: Mode,
    pub started_at: i64,
    pub progress: RunProgress,
    pub report: Report,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunSummary {
    pub id: String,
    pub mode: Mode,
    pub started_at: i64,
    pub completed_at: i64,
    pub report: Report,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Loading,
    Discovering,
    Fetching,
    Preparing,
    Committing,
    Committed,
    Complete,
}

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    version: u32,
    captured_through: Option<i64>,
    watermark: Option<i64>,
    #[serde(default)]
    provider: Value,
    run: Option<ActiveRun>,
    last_run: Option<RunSummary>,
}

#[derive(Serialize)]
struct SavedCheckpoint<'a> {
    version: u32,
    captured_through: Option<i64>,
    watermark: Option<i64>,
    provider: &'a Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    run: Option<&'a ActiveRun>,
    last_run: &'a Option<RunSummary>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ActiveRun {
    id: String,
    mode: Mode,
    started_at: i64,
    provider: Value,
    report: Report,
    domains: BTreeSet<String>,
    progress: RunProgress,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub enum RunProgress {
    Discover { cursor: Value },
    Reconcile { cursor: Value },
    DrainDiscovery { cursor: Value },
    Refresh { remaining: usize },
    Batch { next: Option<Value> },
    Acquire,
    Absence { after: String },
}

struct RequestUsage {
    counter: Option<RequestCounter>,
    baseline: RequestCounts,
    before: RequestCounts,
    totals: BTreeMap<String, u64>,
    last_total: u64,
}

struct Observation<'a> {
    now: i64,
    started: i64,
    run_id: &'a str,
    mode: Mode,
    source: &'a str,
}

pub fn status(storage: &mut PostgresStore) -> Result<Status> {
    let now = chrono::Utc::now().timestamp();
    let scopes = storage
        .read_states::<Checkpoint>()?
        .into_iter()
        .map(|(scope, checkpoint)| {
            let (pending_work, verification, errors) = storage.scope_progress(&scope)?;
            let domains: Vec<_> = scope.split(',').map(str::to_owned).collect();
            let (overdue_refresh_records, oldest_refresh_due_at) =
                storage.overdue_record_refresh(&domains, now)?;
            Ok(ScopeStatus {
                domains,
                initialized: checkpoint.watermark.is_some(),
                watermark: checkpoint.watermark,
                active: checkpoint.run.map(|run| RunStatus {
                    id: run.id,
                    mode: run.mode,
                    started_at: run.started_at,
                    progress: run.progress,
                    report: run.report,
                }),
                last_run: checkpoint.last_run,
                captured_through: checkpoint.captured_through,
                pending_work,
                verification,
                overdue_refresh_records,
                oldest_refresh_due_at,
                errors,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Status {
        source: storage.source().to_owned(),
        revision: storage.revision()?,
        ingestion_schema_bytes: storage.ingestion_bytes()?,
        scopes,
    })
}

impl std::fmt::Display for Phase {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Loading => "loading checkpoint",
            Self::Discovering => "discovering",
            Self::Fetching => "fetching",
            Self::Preparing => "preparing batch",
            Self::Committing => "committing",
            Self::Committed => "committed",
            Self::Complete => "complete",
        })
    }
}

impl Checkpoint {
    fn finish_feed(&mut self, report: &mut Report, started_at: i64) {
        report.feed_complete = report.feed_gaps.is_empty();
        if report.feed_complete {
            self.captured_through = Some(started_at);
        }
    }
}

pub fn sync(
    provider: &mut (impl Source + ?Sized),
    storage: &mut PostgresStore,
    options: SyncOptions,
    now: i64,
    progress: impl FnMut(Phase, &Report),
) -> Result<RunSummary> {
    ensure!(now >= 0, "Invalid acquisition timestamp");
    ensure!(
        provider.source() == storage.source(),
        "Source and storage source do not match"
    );
    if let Some(catalogue) = provider.replication_catalogue() {
        ensure!(
            storage.matches_catalogue(catalogue),
            "Storage scope must match the source catalogue"
        );
    }
    storage.with_writer(|storage| {
        if provider.acquisition().is_some() {
            work::sync(provider, storage, options, now, progress)
        } else {
            sync_flat(provider, storage, options, now, progress)
        }
    })
}

impl RequestUsage {
    fn new(counter: Option<RequestCounter>, report: &Report) -> Self {
        let baseline = counter
            .as_ref()
            .map(RequestCounter::snapshot)
            .unwrap_or_default();
        Self {
            counter,
            last_total: baseline.total,
            baseline,
            before: RequestCounts {
                total: report.requests,
                endpoints: report.request_endpoints.clone(),
            },
            totals: report.request_reasons.clone(),
        }
    }

    fn update(&mut self, report: &mut Report, reason: &str) {
        let Some(counter) = &self.counter else {
            return;
        };
        let after = counter.snapshot();
        let delta = after.total.saturating_sub(self.last_total);
        if delta > 0 {
            *self.totals.entry(reason.into()).or_default() += delta;
            self.last_total = after.total;
        }
        report.requests = self.before.total + after.total.saturating_sub(self.baseline.total);
        report.request_reasons.clone_from(&self.totals);
        report.request_endpoints.clone_from(&self.before.endpoints);
        for (route, count) in after.endpoints {
            let delta =
                count.saturating_sub(self.baseline.endpoints.get(&route).copied().unwrap_or(0));
            if delta > 0 {
                *report.request_endpoints.entry(route).or_default() += delta;
            }
        }
    }
}

fn saved<'a>(checkpoint: &'a Checkpoint, active: Option<&'a ActiveRun>) -> SavedCheckpoint<'a> {
    SavedCheckpoint {
        version: ACQUISITION_VERSION,
        captured_through: checkpoint.captured_through,
        watermark: checkpoint.watermark,
        provider: &checkpoint.provider,
        run: active,
        last_run: &checkpoint.last_run,
    }
}

fn persist(
    storage: &mut PostgresStore,
    checkpoint: &Checkpoint,
    active: Option<&ActiveRun>,
    batch: &Batch,
    seen: &[String],
) -> Result<()> {
    storage.commit(Commit {
        state: &saved(checkpoint, active),
        batch,
        seen,
        run_id: active.map(|run| run.id.as_str()).unwrap_or_default(),
    })
}

impl Observation<'_> {
    fn metadata(
        &self,
        domain: Option<&str>,
        supplied: &Value,
        entry: Option<&Entry>,
        changed: bool,
    ) -> Result<Value> {
        let mut metadata = descriptor(supplied.clone());
        ensure!(metadata.is_object(), "Source metadata must be an object");
        if !changed
            && let Some(entry) = entry
            && entry.metadata["acquisition_version"] == ACQUISITION_VERSION
            && descriptor(entry.metadata.clone()) == metadata
        {
            return Ok(entry.metadata.clone());
        }
        if let Some(domain) = domain {
            metadata["domain"] = json!(domain);
        }
        metadata["source"] = json!(self.source);
        metadata["materialized_at"] = json!(self.now);
        metadata["run_started_at"] = json!(self.started);
        metadata["run_id"] = json!(self.run_id);
        metadata["mode"] = json!(self.mode.name());
        metadata["acquisition_version"] = json!(ACQUISITION_VERSION);
        metadata["content_changed_at"] = if changed {
            json!(self.now)
        } else {
            entry
                .map(|entry| entry.metadata["content_changed_at"].clone())
                .unwrap_or(Value::Null)
        };
        Ok(metadata)
    }
}

fn descriptor(mut metadata: Value) -> Value {
    if let Some(fields) = metadata.as_object_mut() {
        fields.retain(|key, _| {
            !key.starts_with('_') && key != "operation" && !CONTEXT_FIELDS.contains(&key.as_str())
        });
    }
    metadata
}

fn load_checkpoint(storage: &mut PostgresStore) -> Result<Checkpoint> {
    let Some(checkpoint) = storage.read_state::<Checkpoint>()? else {
        return Ok(Checkpoint::default());
    };
    ensure!(
        checkpoint.version == ACQUISITION_VERSION,
        "Invalid acquisition version"
    );
    Ok(checkpoint)
}

fn select_mode(
    watermark: Option<i64>,
    pending: Option<Mode>,
    options: SyncOptions,
) -> Result<Mode> {
    if !options.restart
        && let Some(mode) = pending
    {
        ensure!(
            !options.full || mode == Mode::Full,
            "An incremental sync is unfinished; resume without --full, or use --full --restart"
        );
        return Ok(mode);
    }
    Ok(if options.full || watermark.is_none() {
        Mode::Full
    } else {
        Mode::Incremental
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_initializes_resumes_and_restarts_without_changing_pending_modes_silently() {
        let options = SyncOptions::default();
        assert_eq!(select_mode(None, None, options).unwrap(), Mode::Full);
        assert_eq!(
            select_mode(Some(100), None, options).unwrap(),
            Mode::Incremental
        );
        assert_eq!(
            select_mode(Some(100), Some(Mode::Full), options).unwrap(),
            Mode::Full
        );
        let full = SyncOptions {
            full: true,
            ..options
        };
        assert_eq!(select_mode(Some(100), None, full).unwrap(), Mode::Full);
        assert!(select_mode(Some(100), Some(Mode::Incremental), full).is_err());
        assert_eq!(
            select_mode(
                Some(100),
                Some(Mode::Incremental),
                SyncOptions {
                    restart: true,
                    ..full
                }
            )
            .unwrap(),
            Mode::Full
        );
        assert_eq!(
            select_mode(
                Some(100),
                Some(Mode::Full),
                SyncOptions {
                    restart: true,
                    ..options
                }
            )
            .unwrap(),
            Mode::Incremental
        );
    }
}
