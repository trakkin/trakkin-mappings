use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Instant,
};

use indicatif::FormattedDuration;
use trakkin_mappings_discovery as discovery;

#[derive(Clone, Default)]
pub struct Progress {
    messages: Arc<Mutex<BTreeMap<String, Message>>>,
}

struct Message {
    text: String,
    started: Option<Instant>,
}

impl Progress {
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
