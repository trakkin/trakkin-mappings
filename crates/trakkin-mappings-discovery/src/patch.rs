use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use trakkin_mappings_corpus::{Assertion, Edit, Patch, Snapshot};
use trakkin_mappings_language::{Digest, Identifier, NativeRef, Selection};

use crate::{
    catalog::Catalog,
    rules::Tier,
    select::{Discovered, Occupancy},
    statement::owned,
};

#[derive(Default)]
pub(crate) struct Unavailable(BTreeSet<(NativeRef, Option<Identifier>)>);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Add,
    Retain,
    Update,
    Propose,
    Demote,
    Defer,
    Retire,
    Protect,
    Block,
    Challenge,
    Adopt,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Proof {
    Live,
    Deleted,
    Competing,
    Unavailable,
    Missing,
    Pending,
    Invalid,
    Newer,
    Inconsistent,
    Limit,
}

#[derive(Deserialize, Serialize)]
pub struct Change {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub challenge: Option<Box<crate::Challenge>>,
    pub id: Digest,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous: Option<Digest>,
    pub action: Action,
    pub proof: Proof,
}

pub(crate) struct Decisions<'a> {
    pub patch: Patch,
    pub proposals: Vec<&'a Discovered>,
    pub changes: Vec<Change>,
    pub recheck: Vec<String>,
}

impl Unavailable {
    pub fn record(&mut self, root: NativeRef) {
        self.0.insert((root, None));
    }

    pub fn structure(&mut self, root: NativeRef, target: Option<Identifier>) {
        self.0.insert((root, target));
    }

    pub fn append(&mut self, other: &mut Self) {
        self.0.append(&mut other.0);
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn covers(&self, selection: &Selection) -> bool {
        let root = selection.root.clone();
        self.0.contains(&(root.clone(), None))
            || selection
                .selector
                .as_ref()
                .is_some_and(|selector| self.0.contains(&(root, Some(selector.target.clone()))))
    }
}

fn decide(existing: bool, generated: bool, tier: Option<Tier>, proof: Proof) -> Action {
    if existing && !generated {
        return Action::Protect;
    }
    match (existing, tier, proof) {
        (true, None, Proof::Deleted) => Action::Retire,
        (true, None, Proof::Live) => Action::Challenge,
        (_, _, Proof::Inconsistent | Proof::Limit) => Action::Block,
        (_, _, proof) if proof != Proof::Live => Action::Defer,
        (true, Some(Tier::Commit), _) => Action::Retain,
        (false, Some(Tier::Commit), _) => Action::Add,
        (true, Some(Tier::Propose), _) => Action::Demote,
        (false, Some(Tier::Propose), _) => Action::Propose,
        _ => Action::Defer,
    }
}

async fn endpoint_evidence(
    conn: &mut PgConnection,
    roots: BTreeSet<NativeRef>,
    pins: &BTreeMap<String, i64>,
) -> Result<BTreeMap<NativeRef, (Proof, i64)>> {
    let mut evidence = BTreeMap::new();
    let roots = roots.into_iter().collect::<Vec<_>>();
    for batch in roots.chunks(4096) {
        let refs = batch.iter().map(|root| root.as_str()).collect::<Vec<_>>();
        let rows: Vec<(String, i64, i64, bool, String, bool)> = sqlx::query_as(
            "SELECT
                 p.reference,
                 p.revision AS projected,
                 r.revision AS observed,
                 r.deleted,
                 p.state,
                 EXISTS(
                     SELECT 1 FROM ingestion.acquisitions AS work
                     WHERE
                         work.source = r.source AND work.pending
                         AND work.root IN (r.key, r.metadata ->> 'parent')
                 ) AS pending
             FROM UNNEST($1::text[]) AS requested (root)
             JOIN ingestion.native_projection AS p
                 ON
                     p.source = SPLIT_PART(requested.root, '://', 1)
                     AND p.reference = requested.root
             JOIN ingestion.records AS r ON r.source = p.source AND r.key = p.key",
        )
        .bind(refs)
        .fetch_all(&mut *conn)
        .await?;
        for (reference, projected, observed, deleted, state, pending) in rows {
            let root: NativeRef = reference.parse()?;
            let proof = match pins.get(root.namespace()) {
                None => Proof::Missing,
                Some(pin) if observed > *pin || projected > *pin => Proof::Newer,
                Some(_) if observed != projected => Proof::Unavailable,
                Some(_) if pending => Proof::Pending,
                Some(_) if deleted && state == "deleted" => Proof::Deleted,
                Some(_) if !deleted && state == "present" => Proof::Live,
                Some(_) => Proof::Invalid,
            };
            evidence
                .entry(root)
                .and_modify(|(proof, _)| *proof = Proof::Invalid)
                .or_insert((proof, projected));
        }
    }
    Ok(evidence)
}

pub(crate) async fn decisions<'a>(
    conn: &mut PgConnection,
    mappings: &'a [Discovered],
    unavailable: &Unavailable,
    snapshot: &Snapshot,
    catalog: &Catalog,
    commit: bool,
    mut review: crate::challenges::Review<'_>,
) -> Result<Decisions<'a>> {
    let candidates = mappings
        .iter()
        .map(|mapping| (&mapping.id, mapping))
        .collect::<BTreeMap<_, _>>();
    ensure!(
        candidates.len() == mappings.len(),
        "duplicate selected assertion"
    );
    let mut prior = BTreeSet::new();
    let mut roots = BTreeSet::new();
    let mut include = |(id, existing): (_, Assertion)| {
        if owned(&existing.record) && prior.insert(id) {
            roots.extend(
                existing
                    .record
                    .statement()
                    .selections()
                    .map(|s| s.root.clone()),
            );
        }
    };
    if let Some(references) = catalog.roots() {
        for reference in references {
            let root = reference.parse()?;
            snapshot
                .by_reference(&root, None, usize::MAX)
                .for_each(&mut include);
        }
    } else {
        snapshot.assertions(None, usize::MAX).for_each(include);
    }
    for mapping in mappings {
        roots.extend(crate::consistency::endpoints(mapping).cloned());
    }
    let evidence = endpoint_evidence(conn, roots, catalog.pins.revisions()).await?;
    let endpoint = |root: &NativeRef| evidence.get(root).map_or(Proof::Missing, |e| e.0);
    let prior_proof = |record: &trakkin_mappings_language::Record| {
        record
            .statement()
            .selections()
            .map(|s| {
                let proof = endpoint(&s.root);
                if unavailable.covers(s) {
                    proof.max(Proof::Unavailable)
                } else {
                    proof
                }
            })
            .max()
            .unwrap_or(Proof::Missing)
    };
    let mut reserved = Occupancy::default();
    let mut held = false;
    for id in prior.iter().filter(|id| !candidates.contains_key(*id)) {
        let existing = snapshot.get(id).expect("prior assertion");
        if prior_proof(&existing.record) != Proof::Deleted {
            reserved.reserve(catalog, &existing.evaluated());
            held = true;
        }
    }
    let mut groups = BTreeMap::new();
    for mapping in mappings {
        let mut proof = [&mapping.left, &mapping.right]
            .into_iter()
            .chain(&mapping.endpoints)
            .map(endpoint)
            .max()
            .unwrap();
        if held || unavailable.len() > 0 {
            let record =
                trakkin_mappings_language::parse_record(&mapping.text, Default::default())?;
            proof = proof.max(prior_proof(&record));
            if held && !prior.contains(&mapping.id) {
                let meaning =
                    trakkin_mappings_language::evaluate(&record, &mut Default::default())?;
                if reserved.competes(catalog, &meaning) {
                    proof = proof.max(Proof::Competing);
                }
            }
        }
        let group = groups.entry(mapping.group).or_insert(Proof::Live);
        *group = proof.max(*group);
    }
    crate::consistency::guard(snapshot, mappings, &mut groups)?;
    let mut patch = Patch::default();
    let mut proposals = Vec::new();
    let mut changes = Vec::new();
    let mut recheck = BTreeSet::new();
    for id in prior
        .iter()
        .chain(candidates.keys())
        .copied()
        .collect::<BTreeSet<_>>()
    {
        let current = snapshot.get(id);
        let candidate = candidates.get(id).copied();
        let proof = match candidate {
            Some(mapping) => groups[&mapping.group],
            None => prior_proof(&current.as_ref().expect("prior assertion").record),
        };
        let mut action = decide(
            current.is_some(),
            prior.contains(id),
            candidate.map(|c| c.tier),
            proof,
        );
        let previous = current
            .as_ref()
            .map(|entry| entry.record.revision().clone());
        let challenge = if action == Action::Challenge {
            let revisions = current
                .as_ref()
                .unwrap()
                .record
                .statement()
                .selections()
                .map(|s| (s.root.clone(), evidence[&s.root].1))
                .collect();
            let (decision, details) = review.challenge(id, revisions)?;
            action = decision;
            Some(Box::new(details))
        } else {
            None
        };
        match action {
            Action::Adopt => patch.edits.push(Edit::Replace {
                id: id.clone(),
                expected: previous.clone().unwrap(),
                text: current
                    .as_ref()
                    .unwrap()
                    .record
                    .format_without_annotation(trakkin_mappings_corpus::DISCOVERED),
            }),
            Action::Add => {
                let candidate = candidate.unwrap();
                patch.edits.push(Edit::Add {
                    text: candidate.text.clone(),
                });
                if !commit {
                    proposals.push(candidate);
                }
            }
            Action::Propose => proposals.push(candidate.unwrap()),
            Action::Retain if current.as_ref().unwrap().text != candidate.unwrap().text => {
                action = Action::Update;
                patch.edits.push(Edit::Replace {
                    id: id.clone(),
                    expected: previous.clone().unwrap(),
                    text: candidate.unwrap().text.clone(),
                });
            }
            Action::Retire | Action::Demote => {
                patch.edits.push(Edit::Remove {
                    id: id.clone(),
                    expected: previous.clone().unwrap(),
                });
                if commit && action == Action::Demote {
                    proposals.push(candidate.unwrap());
                }
            }
            _ => {}
        }
        if challenge.is_some() || matches!(action, Action::Block | Action::Defer) {
            if let Some(existing) = &current {
                recheck.extend(
                    existing
                        .record
                        .statement()
                        .selections()
                        .map(|s| s.root.to_string()),
                );
            }
            if let Some(mapping) = candidate {
                recheck.extend(crate::consistency::endpoints(mapping).map(ToString::to_string));
            }
        }
        if action != Action::Retain {
            changes.push(Change {
                challenge,
                id: id.clone(),
                previous,
                action,
                proof,
            });
        }
    }
    review.finish()?;
    Ok(Decisions {
        patch,
        proposals,
        changes,
        recheck: recheck.into_iter().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demotion_and_missing_proof_are_distinct() {
        assert_eq!(
            decide(true, true, Some(Tier::Propose), Proof::Live),
            Action::Demote
        );
        assert_eq!(decide(true, true, None, Proof::Live), Action::Challenge);
        assert_eq!(
            decide(false, false, Some(Tier::Commit), Proof::Inconsistent),
            Action::Block
        );
        assert_eq!(decide(true, true, None, Proof::Invalid), Action::Defer);
        assert_eq!(decide(true, true, None, Proof::Deleted), Action::Retire);
        assert_eq!(decide(true, false, None, Proof::Deleted), Action::Protect);
        assert_eq!(
            decide(false, false, Some(Tier::Commit), Proof::Invalid),
            Action::Defer
        );
        assert_eq!(
            decide(false, false, Some(Tier::Commit), Proof::Live),
            Action::Add
        );
    }

    #[test]
    fn unavailable_structures_protect_only_the_mappings_that_select_them() {
        use trakkin_mappings_language::parse_selection;
        let selection = |text: &str| parse_selection(text).unwrap();
        let mut unavailable = Unavailable::default();
        unavailable.structure(
            "a://work/1".parse().unwrap(),
            Some("volume".parse().unwrap()),
        );
        unavailable.record("a://work/2".parse().unwrap());
        assert!(unavailable.covers(&selection("a://work/1 :: volume(volume=1..)")));
        assert!(!unavailable.covers(&selection("a://work/1 :: chapter(chapter=1..)")));
        assert!(!unavailable.covers(&selection("a://work/1")));
        assert!(unavailable.covers(&selection("a://work/2 :: chapter(chapter=1..)")));
        assert!(unavailable.covers(&selection("a://work/2")));
    }
}
