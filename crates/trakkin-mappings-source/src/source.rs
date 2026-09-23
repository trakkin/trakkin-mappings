use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Discovered {
    pub key: String,
    #[serde(flatten)]
    pub action: Discovery,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Discovery {
    Observe { payload: Value },
    Fetch,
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

pub trait Source {
    fn source(&self) -> &str;

    fn record_domain<'a>(&self, key: &'a str) -> Option<&'a str>;

    fn request_counter(&self) -> Option<crate::RequestCounter> {
        None
    }

    fn restore(&mut self, _checkpoint: &Value) -> Result<()> {
        Ok(())
    }

    fn required_catalogue_domains(&self) -> Vec<&str> {
        Vec::new()
    }

    fn checkpoint(&self) -> Value {
        Value::Null
    }

    fn discover(
        &mut self,
        mode: Mode,
        watermark: Option<i64>,
        cursor: &Value,
        until: i64,
    ) -> Result<Page>;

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
        }
    }

    pub fn observe(key: String, payload: Value) -> Self {
        Self {
            key,
            action: Discovery::Observe { payload },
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
