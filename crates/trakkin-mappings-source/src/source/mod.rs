mod refresh;
mod task;

pub use refresh::RefreshPolicy;
pub use task::*;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Acquisition, inventory::InventoryDiscovery};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Discovered {
    pub key: String,
    #[serde(flatten)]
    pub action: Discovery,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub verification: bool,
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
    pub memberships: Vec<Membership>,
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
}

pub trait Source {
    fn source(&self) -> &str;

    fn record_domain<'a>(&self, key: &'a str) -> Option<&'a str>;

    fn replication_catalogue(&self) -> Option<crate::registry::Catalogue> {
        None
    }

    fn is_fatal_error(&self, _error: &anyhow::Error) -> bool {
        false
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

    fn assemble(
        &self,
        _root: &str,
        pieces: &[Acquired],
        _retained: &mut std::collections::BTreeSet<String>,
    ) -> Result<Vec<Snapshot>> {
        Ok(pieces
            .iter()
            .flat_map(|piece| piece.records.clone())
            .collect())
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

    fn fetch(&mut self, requests: &[FetchRequest]) -> Result<Vec<Option<Value>>>;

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
        }
    }

    pub fn confirm_absent(key: String, stored_only: bool) -> Self {
        Self {
            key,
            action: Discovery::ConfirmAbsent { stored_only },
            reason: None,
            verification: false,
        }
    }

    pub fn absent(key: String, evidence: Value) -> Self {
        Self {
            key,
            action: Discovery::Absent { evidence },
            reason: None,
            verification: false,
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
