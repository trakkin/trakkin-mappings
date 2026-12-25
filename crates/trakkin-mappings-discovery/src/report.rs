use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use trakkin_mappings_corpus::Snapshot;
use trakkin_mappings_language::Digest;
use trakkin_mappings_source::registry::definition;

use crate::{
    discover::Discovery,
    patch::{Changes, Update},
};

/// Changes below this number are never unusual.
const FEW: usize = 50;

/// On a normal day, a source loses about 0.02 percent and discovery changes even less.
const LOST_FROM_SOURCE: f64 = 0.005;
const REMOVED: f64 = 0.01;
const ADDED: f64 = 0.05;

/// What a run did or, while it awaits a review, would do.
#[derive(Deserialize, Serialize)]
pub struct Report {
    pub run: String,
    pub base: String,
    pub base_tree: Option<String>,
    pub candidate_tree: Option<String>,
    pub commit: Option<String>,
    pub patch_digest: Digest,
    pub awaiting_review: bool,
    pub alerts: Vec<String>,
    #[serde(flatten)]
    pub changes: Changes,
    pub mappings: BTreeMap<String, Changes>,
    pub suggestions: usize,
    pub sources: BTreeMap<String, Size>,
    pub projections: BTreeMap<String, String>,
}

/// How much a source listed at one revision. Units only count for entries that were compared.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Size {
    pub revision: i64,
    pub entries: usize,
    /// How many entries have a mapping.
    pub mapped: usize,
    pub units: usize,
}

impl Report {
    pub(crate) fn new(
        run: String,
        snapshot: &Snapshot,
        discovery: &Discovery,
        update: &Update,
        previous: &BTreeMap<String, Size>,
    ) -> Self {
        let sources = discovery.sources.clone();
        let projection = |source: &String| {
            let definition = definition(source).expect("an indexed source is registered");
            (source.clone(), definition.fingerprint())
        };
        Self {
            run,
            base: snapshot.commit().to_string(),
            base_tree: None,
            candidate_tree: None,
            commit: None,
            patch_digest: update.digest(snapshot),
            awaiting_review: false,
            alerts: alerts(previous, &sources, &update.changes),
            changes: Changes::total(update.changes.values()),
            mappings: update.changes.clone(),
            suggestions: discovery.suggestions.len(),
            projections: sources.keys().map(projection).collect(),
            sources,
        }
    }

    pub fn revision(&self) -> &str {
        self.commit.as_deref().unwrap_or(&self.base)
    }

    pub fn commit_message(&self) -> String {
        let Changes {
            added,
            changed,
            removed,
            ..
        } = self.changes;
        format!(
            "data(discovery): update mappings (+{added} ~{changed} -{removed})\n\nTrakkin-Discovery-Run: {}",
            self.run
        )
    }
}

/// Says what looks unlike a normal day.
fn alerts(
    previous: &BTreeMap<String, Size>,
    sources: &BTreeMap<String, Size>,
    mappings: &BTreeMap<String, Changes>,
) -> Vec<String> {
    let unusual =
        |count: usize, of: usize, limit: f64| count > FEW && count as f64 > of as f64 * limit;
    let mut alerts = Vec::new();
    for (source, before) in previous {
        let now = sources.get(source).copied().unwrap_or_default();
        for (what, before, now) in [
            ("entries", before.entries, now.entries),
            ("units", before.units, now.units),
        ] {
            let lost = before.saturating_sub(now);
            if unusual(lost, before, LOST_FROM_SOURCE) {
                alerts.push(format!("{source} lost {lost} of {before} {what}"));
            }
        }
    }
    for (label, changes) in mappings {
        let before = changes.changed + changes.removed + changes.kept;
        if unusual(changes.removed, before, REMOVED) {
            alerts.push(format!(
                "{label} would lose {} of {before} mappings",
                changes.removed
            ));
        }
        if before > 0 && unusual(changes.added, before, ADDED) {
            alerts.push(format!(
                "{label} would gain {} mappings on top of {before}",
                changes.added
            ));
        }
    }
    alerts
}

#[test]
fn only_unusual_days_raise_alerts() {
    let size = |entries, units| Size {
        revision: 1,
        entries,
        mapped: 0,
        units,
    };
    let source = |size| BTreeMap::from([("example.left".to_owned(), size)]);
    let day = |added, removed, kept| {
        let changes = Changes {
            added,
            removed,
            kept,
            changed: 0,
        };
        BTreeMap::from([("example.left <=> example.right".to_owned(), changes)])
    };
    let before = source(size(1_000, 100_000));
    let count = |now, day| alerts(&before, &source(now), &day).len();
    assert_eq!(count(size(990, 99_900), day(400, 90, 10_000)), 0);
    assert_eq!(count(size(1_000, 99_000), day(0, 0, 10_000)), 1);
    assert_eq!(count(size(1_000, 100_000), day(600, 200, 10_000)), 2);
    assert_eq!(count(size(1_000, 100_000), day(10_000, 0, 0)), 0);
}
