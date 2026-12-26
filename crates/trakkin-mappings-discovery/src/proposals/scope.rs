use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use trakkin_mappings_corpus::{Edit, Patch, Snapshot};
use trakkin_mappings_language::{Digest, NativeRef, domain_digest, parse_record};

const MAX_ROOTS: usize = 256;
const MAX_ASSERTIONS: usize = 1024;

pub(crate) type Additions<'a> = BTreeMap<&'a NativeRef, Vec<&'a NativeRef>>;

// A change to a connected mapping can invalidate a review even if the patch still applies.
pub fn review_scope(snapshot: &Snapshot, patch: &Patch) -> Result<Option<Digest>> {
    let mut roots = BTreeSet::new();
    for edit in &patch.edits {
        if let Edit::Replace { id, .. } | Edit::Remove { id, .. } = edit {
            let Some(previous) = snapshot.get(id) else {
                return Ok(None);
            };
            let selections = previous.record.statement().selections();
            roots.extend(selections.map(|selection| selection.root.clone()));
        }
        if let Edit::Add { text } | Edit::Replace { text, .. } = edit {
            let record = parse_record(text, Default::default())?;
            let selections = record.statement().selections();
            roots.extend(selections.map(|selection| selection.root.clone()));
        }
    }
    let Some((_, versions)) = component(snapshot, &Additions::new(), roots.iter()) else {
        return Ok(None);
    };
    let digest = domain_digest(
        "trakkin:review-scope:v1",
        &serde_json::to_vec(&(&roots, versions))?,
    );
    Ok(Some(digest))
}

pub(super) fn component<'a>(
    snapshot: &Snapshot,
    additions: &Additions,
    roots: impl Iterator<Item = &'a NativeRef>,
) -> Option<(BTreeSet<NativeRef>, BTreeMap<Digest, Digest>)> {
    let mut pending = roots.cloned().collect::<Vec<_>>();
    let mut visited = BTreeSet::new();
    let mut versions = BTreeMap::new();
    while let Some(root) = pending.pop() {
        if !visited.insert(root.clone()) {
            continue;
        }
        for (id, assertion) in snapshot.by_reference(&root, None, MAX_ASSERTIONS + 1) {
            let record = &assertion.record;
            versions.insert(id.clone(), record.revision().clone());
            let selections = record.statement().selections();
            pending.extend(selections.map(|selection| selection.root.clone()));
        }
        let added = additions.get(&root).into_iter().flatten();
        pending.extend(added.map(|root| (*root).clone()));
        if visited.len() > MAX_ROOTS || versions.len() > MAX_ASSERTIONS {
            return None;
        }
    }
    Some((visited, versions))
}
