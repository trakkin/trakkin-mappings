use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use anyhow::{Result, ensure};
use tokio_util::sync::CancellationToken;
use trakkin_mappings_discovery as discovery;
use trakkin_mappings_maintenance::Queue;

#[derive(Clone, Default)]
pub struct Progress {
    id: Option<i64>,
    pub(crate) cancel: CancellationToken,
    messages: Arc<Mutex<BTreeMap<String, String>>>,
}

impl Progress {
    pub(super) fn new(id: i64) -> Self {
        Self {
            id: Some(id),
            ..Self::default()
        }
    }

    pub fn check(&self) -> Result<()> {
        ensure!(!self.cancel.is_cancelled(), "Job cancelled");
        Ok(())
    }

    pub fn discovery_job(&self) -> Option<discovery::JobControl> {
        let id = self.id?;
        Some(discovery::JobControl {
            cancel: self.cancel.clone(),
            begin_finalization: Arc::new(move |pool| {
                Box::pin(async move { Queue::new(pool).begin_finalization(id).await })
            }),
        })
    }

    pub fn set(&self, message: impl Into<String>) {
        self.source("", message);
    }

    pub fn source(&self, source: &str, message: impl Into<String>) {
        self.messages
            .lock()
            .expect("job progress")
            .insert(source.into(), message.into());
    }

    pub(super) fn message(&self) -> String {
        self.messages
            .lock()
            .expect("job progress")
            .iter()
            .map(|(key, message)| {
                if key.is_empty() {
                    message.clone()
                } else {
                    format!("{key}: {message}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}
