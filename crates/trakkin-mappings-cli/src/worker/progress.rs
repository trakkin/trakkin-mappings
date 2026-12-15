use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Instant,
};

use anyhow::{Result, ensure};
use indicatif::FormattedDuration;
use tokio_util::sync::CancellationToken;
use trakkin_mappings_discovery as discovery;
use trakkin_mappings_maintenance::Queue;

#[derive(Clone, Default)]
pub struct Progress {
    id: Option<i64>,
    pub(crate) cancel: CancellationToken,
    messages: Arc<Mutex<BTreeMap<String, Message>>>,
}

struct Message {
    text: String,
    started: Option<Instant>,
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

    pub fn discovery(&self, step: &discovery::Progress) {
        self.update("", step.to_string(), step.rule.is_some().then(Instant::now));
    }

    pub fn set(&self, message: impl Into<String>) {
        self.source("", message);
    }

    pub fn source(&self, source: &str, message: impl Into<String>) {
        self.update(source, message.into(), None);
    }

    fn update(&self, source: &str, text: String, started: Option<Instant>) {
        self.messages
            .lock()
            .expect("job progress")
            .insert(source.into(), Message { text, started });
    }

    pub(super) fn message(&self) -> String {
        self.messages
            .lock()
            .expect("job progress")
            .iter()
            .map(|(key, message)| {
                let text = &message.text;
                if let Some(started) = message.started {
                    format!("{text} ({} elapsed)", FormattedDuration(started.elapsed()))
                } else if key.is_empty() {
                    text.clone()
                } else {
                    format!("{key}: {text}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}
