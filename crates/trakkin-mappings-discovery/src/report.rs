use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use trakkin_mappings_corpus::{Edit, Patch, Snapshot};
use trakkin_mappings_language::{Digest, domain_digest};

use crate::{
    align::Alignment,
    catalog::Catalog,
    pairs::RuleStats,
    patch::{Action, Change},
    rules::{RuleSet, examples::ExampleOutcome},
    select::Selection,
    semantics::Engine,
    verify::Verification,
};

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
    pub engine: Digest,
    pub projections: BTreeMap<String, String>,
    pub changes: Vec<Change>,
    pub as_of: String,
    pub deferred: usize,
    #[serde(default)]
    pub blocked: usize,
    pub run: String,
    pub ruleset: Digest,
    pub base: String,
    pub base_tree: Option<String>,
    pub candidate_tree: Option<String>,
    pub commit: Option<String>,
    pub digest: Digest,
    pub items: usize,
    pub incremental: bool,
    #[serde(default)]
    pub identifier_pairs_refreshed: Option<u64>,
    #[serde(default)]
    pub identifiers_rebuilt: bool,
    pub add: usize,
    pub replace: usize,
    pub withdraw: usize,
    pub unavailable: usize,
    pub verified: Verification,
    pub accepted: BTreeMap<String, Accepted>,
    pub rules: BTreeMap<String, RuleStats>,
    pub alignment: BTreeMap<String, Alignment>,
    pub pins: BTreeMap<String, i64>,
}

pub(crate) struct Outcome<'a> {
    pub run: String,
    pub engine: Engine,
    pub rules: BTreeMap<String, RuleStats>,
    pub alignment: BTreeMap<String, Alignment>,
    pub selection: &'a Selection,
    pub selection_digest: Option<Digest>,
    pub patch: &'a Patch,
}

#[derive(Serialize)]
pub struct RuleCheck {
    pub items: usize,
    pub rules: BTreeMap<String, RuleStats>,
    pub examples: Vec<ExampleOutcome>,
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
        outcome: Outcome<'_>,
        ruleset: &RuleSet,
        snapshot: &Snapshot,
        catalog: &Catalog,
    ) -> Self {
        let Outcome {
            run,
            engine,
            rules,
            alignment,
            selection,
            selection_digest,
            patch,
        } = outcome;
        let count =
            |wanted: fn(&Edit) -> bool| patch.edits.iter().filter(|edit| wanted(edit)).count();
        let digest = selection_digest.unwrap_or_else(|| {
            let mut published = selection
                .mappings
                .iter()
                .map(|mapping| format!("{} {:?}", mapping.id, mapping.tier))
                .collect::<Vec<_>>();
            published.sort_unstable();
            domain_digest(
                "trakkin:discovery-selection:v1",
                published.join("\n").as_bytes(),
            )
        });
        Self {
            as_of: ruleset.as_of.to_string(),
            engine: engine.fingerprint,
            projections: engine.projections,
            changes: Vec::new(),
            deferred: 0,
            blocked: 0,
            run,
            ruleset: ruleset.digest(),
            base: snapshot.commit().to_string(),
            base_tree: None,
            candidate_tree: None,
            commit: None,
            digest,
            items: catalog.rows.len(),
            incremental: catalog.roots().is_some(),
            identifier_pairs_refreshed: None,
            identifiers_rebuilt: false,
            add: count(|edit| matches!(edit, Edit::Add { .. })),
            replace: count(|edit| matches!(edit, Edit::Replace { .. })),
            withdraw: count(|edit| matches!(edit, Edit::Remove { .. })),
            unavailable: selection.unavailable.len(),
            verified: selection.verified.clone(),
            accepted: selection.accepted.clone(),
            rules,
            alignment,
            pins: catalog.pins.revisions().clone(),
        }
    }

    pub fn revision(&self) -> &str {
        self.commit.as_deref().unwrap_or(&self.base)
    }

    pub fn commit_message(&self) -> String {
        format!(
            "data(discovery): update mappings (+{} ~{} -{})\n\nTrakkin-Discovery-Run: {}\nTrakkin-Discovery-Engine: {}\nTrakkin-Discovery-Rules: {}",
            self.add, self.replace, self.withdraw, self.run, self.engine, self.ruleset
        )
    }

    pub(crate) fn record(&mut self, changes: Vec<Change>) {
        let count = |action| changes.iter().filter(|c| c.action == action).count();
        self.deferred = count(Action::Defer);
        self.blocked = count(Action::Block);
        self.changes = changes;
    }
}

impl RuleCheck {
    pub fn failures(&self) -> usize {
        self.examples
            .iter()
            .filter(|example| !example.passed)
            .count()
    }
}
