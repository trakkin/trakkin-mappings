use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use trakkin_mappings_corpus::{Patch, Snapshot};
use trakkin_mappings_language::Digest;

use crate::{catalog::Catalog, pairs::RuleStats, select::Selection, verify::Verification};

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Accepted {
    pub count: usize,
    #[serde(default)]
    pub samples: Vec<String>,
    #[serde(skip)]
    sample_ids: Vec<Digest>,
}

#[derive(Deserialize, Serialize)]
pub struct Report {
    pub base: String,
    pub commit: Option<String>,
    pub items: usize,
    pub add: usize,
    pub verified: Verification,
    pub accepted: BTreeMap<String, Accepted>,
    pub rules: BTreeMap<String, RuleStats>,
    pub pins: BTreeMap<String, i64>,
}

impl Accepted {
    pub(crate) fn record(
        &mut self,
        id: &Digest,
        sample: impl FnOnce() -> anyhow::Result<String>,
    ) -> anyhow::Result<()> {
        self.count += 1;
        let index = self.sample_ids.partition_point(|other| other < id);
        if index < 3 {
            self.sample_ids.insert(index, id.clone());
            self.samples.insert(index, sample()?);
            self.samples.truncate(3);
            self.sample_ids.truncate(3);
        }
        Ok(())
    }
}

impl Report {
    pub(crate) fn new(
        selection: Selection,
        rules: BTreeMap<String, RuleStats>,
        patch: &Patch,
        snapshot: &Snapshot,
        catalog: &Catalog,
    ) -> Self {
        Self {
            base: snapshot.commit().to_string(),
            commit: None,
            items: catalog.rows.len(),
            add: patch.edits.len(),
            verified: selection.verified,
            accepted: selection.accepted,
            rules,
            pins: catalog.pins.revisions().clone(),
        }
    }

    pub fn commit_message(&self) -> String {
        format!("data(discovery): update mappings (+{})", self.add)
    }
}
