mod refresh;
mod task;

pub use refresh::RefreshPolicy;
pub use task::*;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Acquisition, inventory::InventoryDiscovery, storage::Record};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Discovered {
    pub key: String,
    #[serde(flatten)]
    pub action: Discovery,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub verification: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_metadata: Option<Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Discovery {
    Observe { payload: Value },
    Acquire { task: Box<TaskDescriptor> },
    ConfirmAbsent { stored_only: bool },
    Absent { evidence: Value },
}

#[derive(Debug, Default)]
pub struct Page {
    pub changes: Vec<Discovered>,
    pub next: Option<Value>,
    pub feed_gap: Option<String>,
    pub repairs: Vec<String>,
    pub memberships: Vec<Membership>,
    pub drain_before_next: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Incremental,
    Full,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Resume {
    Cursor,
    Restart,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Membership {
    pub parent: String,
    pub members: std::collections::BTreeSet<String>,
}

#[derive(Debug)]
pub struct ObservedRecord {
    pub payload: Value,
    pub metadata: Option<Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FetchRequest {
    pub key: String,
    pub descriptor: Value,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Snapshot {
    pub key: String,
    pub value: Option<Value>,
    pub descriptor: TaskDescriptor,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct WorkRequest {
    pub root: String,
    pub descriptor: TaskDescriptor,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Acquired {
    pub records: Vec<Snapshot>,
    pub tasks: Vec<TaskRequest>,
    pub related: Vec<WorkRequest>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "task::present"
    )]
    pub part: Option<Value>,
    pub reconcile: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<i64>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub retained: std::collections::BTreeSet<String>,
    pub repair: Option<String>,
    #[serde(default)]
    pub parents: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SupplementalOutcome {
    None,
    Failed,
    Recovered,
}

pub trait Source {
    fn source(&self) -> &str;

    fn record_domain<'a>(&self, key: &'a str) -> Option<&'a str>;

    fn replication_catalogue(&self) -> Option<crate::registry::Catalogue> {
        None
    }

    fn max_incremental_age(&self) -> Option<i64> {
        None
    }

    fn is_fatal_error(&self, _error: &anyhow::Error) -> bool {
        false
    }

    fn requires_root_restart(&self, _error: &anyhow::Error) -> bool {
        false
    }

    fn verification_domains(&self) -> Vec<&str> {
        Vec::new()
    }

    fn refresh_policy(&self, _domain: &str) -> RefreshPolicy {
        RefreshPolicy::OnChange
    }

    fn flat_refresh_limit(&self) -> usize {
        0
    }

    fn record_refresh_policy(&self, key: &str, _payload: &Value) -> RefreshPolicy {
        self.record_domain(key)
            .map_or(RefreshPolicy::OnChange, |domain| {
                self.refresh_policy(domain)
            })
    }

    fn prepare_record_observation(
        &self,
        key: &str,
        payload: &Value,
        _previous: Option<&crate::storage::Entry>,
        _metadata: &mut Value,
    ) -> (RefreshPolicy, SupplementalOutcome) {
        (
            self.record_refresh_policy(key, payload),
            SupplementalOutcome::None,
        )
    }

    fn same_primary_payload(&self, previous: &Value, current: &Value) -> bool {
        previous == current
    }

    fn request_counter(&self) -> Option<crate::RequestCounter> {
        None
    }

    fn acquisition(&self) -> Option<Acquisition<'_>> {
        None
    }

    fn acquire(&mut self, tasks: &[AcquisitionRequest]) -> Result<Vec<Result<Acquired>>> {
        if let Some(acquired) = self.acquisition().map(|worker| worker.collect(tasks)) {
            return acquired;
        }
        anyhow::bail!("Source does not implement queued acquisition")
    }

    fn assemble(&self, _root: &str, pieces: &[Acquired]) -> Result<Vec<Snapshot>> {
        Ok(pieces
            .iter()
            .flat_map(|piece| piece.records.clone())
            .collect())
    }

    fn assemble_with_saved(
        &self,
        root: &str,
        pieces: &[Acquired],
        _saved: &mut dyn FnMut(&str) -> Result<Option<Record>>,
        _retained: &mut std::collections::BTreeSet<String>,
    ) -> Result<Vec<Snapshot>> {
        self.assemble(root, pieces)
    }

    fn parent_domain(&self, _key: &str) -> Option<&str> {
        None
    }

    fn defer_parent(&self, _discovery: &Discovered, _mode: Mode) -> bool {
        false
    }

    fn related_work(
        &self,
        piece: &Acquired,
        _current_parent: &mut dyn FnMut(&str) -> Result<Option<std::sync::Arc<Record>>>,
    ) -> Result<Vec<WorkRequest>> {
        Ok(piece.related.clone())
    }

    fn acquisition_record_key(&self, _task: &TaskRequest) -> Option<String> {
        None
    }

    fn membership_scope(
        &self,
        _task: &TaskRequest,
    ) -> Result<Option<serde_json::Map<String, Value>>> {
        Ok(None)
    }

    fn resume(&self, mode: Mode) -> Resume {
        match mode {
            Mode::Incremental => Resume::Cursor,
            Mode::Full => Resume::Restart,
        }
    }

    fn checkpoint_on_restart(&self, committed: Value) -> Value {
        committed
    }

    fn restore(&mut self, _checkpoint: &Value) -> Result<()> {
        Ok(())
    }

    fn absence(&self, key: String) -> Discovered {
        Discovered::confirm_absent(key, false)
    }

    fn required_catalogue_domains(&self) -> Vec<&str> {
        Vec::new()
    }

    fn checkpoint(&self) -> Value {
        Value::Null
    }

    fn record_metadata(&self, _key: &str, _payload: &Value) -> Option<Value> {
        None
    }

    fn discover(
        &mut self,
        mode: Mode,
        watermark: Option<i64>,
        cursor: &Value,
        until: i64,
    ) -> Result<Page>;

    fn reconcile_inventory_due(&self, _watermark: i64, _until: i64) -> bool {
        false
    }

    fn inventory_discovery(&mut self) -> Option<&mut dyn InventoryDiscovery> {
        None
    }

    fn fetch(&mut self, requests: &[FetchRequest]) -> Result<Vec<Option<ObservedRecord>>>;

    fn fetch_batch_size(&self) -> usize {
        1000
    }
}

impl Discovered {
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn acquire(key: String, task: TaskDescriptor) -> Self {
        Self {
            key,
            action: Discovery::Acquire {
                task: Box::new(task),
            },
            reason: None,
            verification: false,
            record_metadata: None,
        }
    }

    pub fn fetch(key: String) -> Self {
        Self::acquire(key, TaskDescriptor::default())
    }

    pub fn observe(key: String, payload: Value) -> Self {
        Self {
            key,
            action: Discovery::Observe { payload },
            reason: None,
            verification: false,
            record_metadata: None,
        }
    }

    pub fn observed(key: String, record: ObservedRecord) -> Self {
        Self {
            record_metadata: record.metadata,
            ..Self::observe(key, record.payload)
        }
    }

    pub fn confirm_absent(key: String, stored_only: bool) -> Self {
        Self {
            key,
            action: Discovery::ConfirmAbsent { stored_only },
            reason: None,
            verification: false,
            record_metadata: None,
        }
    }

    pub fn absent(key: String, evidence: Value) -> Self {
        Self {
            key,
            action: Discovery::Absent { evidence },
            reason: None,
            verification: false,
            record_metadata: None,
        }
    }

    pub fn task(&self) -> Option<&TaskDescriptor> {
        match &self.action {
            Discovery::Acquire { task } => Some(task),
            _ => None,
        }
    }
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Incremental => "incremental",
            Self::Full => "full",
        }
    }
}

impl From<Value> for ObservedRecord {
    fn from(payload: Value) -> Self {
        Self {
            payload,
            metadata: None,
        }
    }
}
