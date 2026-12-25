use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use trakkin_mappings_corpus::{Edit, Patch, Snapshot};
use trakkin_mappings_language::{Digest, Record, domain_digest};

use crate::{
    catalog::Catalog,
    discover::{Discovery, Found},
    statement::owned,
};

/// How many mappings a run adds, changes, removes and keeps. Contributions only count when they
/// follow their units.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
pub struct Changes {
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
    pub kept: usize,
}

/// The way from what discovery published before to what it found now.
pub(crate) struct Update<'a> {
    pub patch: Patch,
    pub added: Vec<&'a Found>,
    /// By the two sources that a mapping connects.
    pub changes: BTreeMap<String, Changes>,
}

impl Changes {
    pub fn total<'a>(all: impl Iterator<Item = &'a Self>) -> Self {
        all.fold(Self::default(), |sum, next| Self {
            added: sum.added + next.added,
            changed: sum.changed + next.changed,
            removed: sum.removed + next.removed,
            kept: sum.kept + next.kept,
        })
    }
}

impl<'a> Update<'a> {
    pub fn new(snapshot: &Snapshot, catalog: &Catalog, discovery: &'a Discovery) -> Self {
        let mut added = discovery
            .mappings
            .iter()
            .map(|found| (&found.id, found))
            .collect::<HashMap<_, _>>();
        let followed = discovery.followed.values();
        let mut followed = followed
            .map(|record| (record.assertion_id(), record))
            .collect::<BTreeMap<_, _>>();
        let mut patch = Patch::default();
        let mut changes = BTreeMap::<_, Changes>::new();
        for (id, existing) in snapshot.assertions(None, usize::MAX) {
            let found = added.remove(id);
            let contributed = !owned(&existing.record);
            let moved = discovery.followed.contains_key(id);
            if contributed && !moved {
                continue;
            }
            let changes = changes.entry(sources(&existing.record)).or_default();
            changes.changed += usize::from(moved);
            let text = match followed.remove(id) {
                Some(record) => Some(record.format()),
                None => found.map(|found| found.text.clone()),
            };
            let expected = existing.record.revision().clone();
            match text {
                Some(text) if text == existing.text => changes.kept += 1,
                Some(text) => {
                    changes.changed += usize::from(!contributed);
                    patch.edits.push(Edit::Replace {
                        id: id.clone(),
                        expected,
                        text,
                    });
                }
                None => {
                    changes.removed += usize::from(!contributed);
                    patch.edits.push(Edit::Remove {
                        id: id.clone(),
                        expected,
                    });
                }
            }
        }
        patch
            .edits
            .extend(followed.into_values().map(|record| Edit::Add {
                text: record.format(),
            }));
        let mut added = added.into_values().collect::<Vec<_>>();
        added.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        for found in &added {
            let namespaces = found
                .entries
                .iter()
                .map(|entry| catalog.get(*entry).reference.namespace());
            changes.entry(label(namespaces)).or_default().added += 1;
            patch.edits.push(Edit::Add {
                text: found.text.clone(),
            });
        }
        Self {
            patch,
            added,
            changes,
        }
    }

    /// Identifies what a run would do, so that exactly this can be approved.
    pub fn digest(&self, snapshot: &Snapshot) -> Digest {
        let edits = self.patch.edits.iter();
        let edits = edits
            .map(|edit| match edit {
                Edit::Add { text } => serde_json::json!(["add", text]),
                Edit::Remove { id, expected } => serde_json::json!(["remove", id, expected]),
                Edit::Replace { id, expected, text } => {
                    serde_json::json!(["replace", id, expected, text])
                }
            })
            .collect::<Vec<_>>();
        let bytes = serde_json::to_vec(&(snapshot.commit().as_str(), edits));
        domain_digest(
            "trakkin:reviewed-patch:v1",
            &bytes.expect("a patch serializes"),
        )
    }
}

fn sources(record: &Record) -> String {
    let selections = record.statement().selections();
    label(selections.map(|selection| selection.root.namespace()))
}

fn label<'a>(namespaces: impl Iterator<Item = &'a str>) -> String {
    let distinct = namespaces.collect::<BTreeSet<_>>();
    distinct.into_iter().collect::<Vec<_>>().join(" <=> ")
}
