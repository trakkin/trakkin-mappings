use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::inventory::InventoryDiscovery;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Discovered {
    pub key: String,
    #[serde(flatten)]
    pub action: Discovery,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Discovery {
    Observe { payload: Value },
    Fetch,
    ConfirmAbsent,
    Absent { evidence: Value },
}

#[derive(Debug, Default)]
pub struct Page {
    pub changes: Vec<Discovered>,
    pub next: Option<Value>,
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

pub trait Source {
    fn source(&self) -> &str;

    fn record_domain<'a>(&self, key: &'a str) -> Option<&'a str>;

    fn request_counter(&self) -> Option<crate::RequestCounter> {
        None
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
        Discovered::confirm_absent(key)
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

    fn inventory_discovery(&mut self) -> Option<&mut dyn InventoryDiscovery> {
        None
    }

    fn fetch(&mut self, keys: &[String]) -> Result<Vec<Option<Value>>>;

    fn fetch_batch_size(&self) -> usize {
        1000
    }
}

impl Discovered {
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn fetch(key: String) -> Self {
        Self {
            key,
            action: Discovery::Fetch,
            reason: None,
        }
    }

    pub fn observe(key: String, payload: Value) -> Self {
        Self {
            key,
            action: Discovery::Observe { payload },
            reason: None,
        }
    }

    pub fn confirm_absent(key: String) -> Self {
        Self {
            key,
            action: Discovery::ConfirmAbsent,
            reason: None,
        }
    }

    pub fn absent(key: String, evidence: Value) -> Self {
        Self {
            key,
            action: Discovery::Absent { evidence },
            reason: None,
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
