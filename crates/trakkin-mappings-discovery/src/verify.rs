use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
};

use serde::Serialize;
use trakkin_mappings_corpus::Snapshot;
use trakkin_mappings_language::{
    Comparison, Digest, EvaluationBudget, Meaning, Polarity, Record, compare_meanings, evaluate,
    parse_record, resolve,
};
use trakkin_mappings_source::{
    projection::{Checker, Finding, FindingKind},
    storage::{Input, with_observation_batches},
};

use crate::{catalog::Catalog, claim::Claim, statement::owned};

#[derive(Clone, Default, serde::Deserialize, Serialize)]
pub struct Verification {
    pub checked: usize,
    pub cached: usize,
    pub with_findings: usize,
    pub errors: usize,
    pub address_conflicts: BTreeSet<Digest>,
    pub findings: BTreeMap<FindingKind, usize>,
    pub samples: BTreeMap<Digest, Vec<Finding>>,
}

pub(crate) struct Mapping {
    pub claim: Claim,
    pub id: Digest,
    pub record: Record,
    pub meaning: Meaning,
    pub fingerprint: Digest,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Excluded {
    Duplicate,
    Conflict,
}

#[derive(Eq, PartialEq)]
pub(crate) enum Freshness {
    Cached,
    Fresh(Vec<Input>),
    Uncacheable,
}

impl Verification {
    pub(crate) fn record(&mut self, id: &Digest, findings: &[Finding], cached: bool) {
        self.checked += 1;
        self.cached += usize::from(cached);
        if findings.is_empty() {
            return;
        }
        self.with_findings += 1;
        self.errors += findings.iter().filter(|f| !f.informational()).count();
        for finding in findings {
            *self.findings.entry(finding.kind).or_default() += 1;
        }
        if self.samples.len() < 30 {
            self.samples
                .insert(id.clone(), findings.iter().take(10).cloned().collect());
        }
    }
}

pub fn verify(
    url: &str,
    snapshot: &Snapshot,
    connections: NonZeroUsize,
) -> anyhow::Result<Verification> {
    let mut records = snapshot.assertions(None, usize::MAX);
    let batches = std::iter::from_fn(|| {
        let batch = records.by_ref().take(8).collect::<Vec<_>>();
        (!batch.is_empty()).then_some(batch)
    });
    let mut report = Verification::default();
    with_observation_batches(
        url,
        connections,
        batches,
        |reader, records| {
            let mut checker = Checker::new(reader);
            checker.prefetch(records.iter().map(|(_, row)| &row.record))?;
            Ok(records
                .iter()
                .map(|(id, row)| (*id, checker.check(&row.record)))
                .collect::<Vec<_>>())
        },
        |checked| {
            for (id, findings) in checked {
                report.record(id, &findings, false);
            }
            Ok(())
        },
    )?;
    Ok(report)
}

impl Mapping {
    pub fn resolve(catalog: &Catalog, snapshot: &Snapshot, claim: Claim) -> Result<Self, Excluded> {
        let record = parse_record(&claim.text(catalog), Default::default())
            .map_err(|_| Excluded::Conflict)?;
        let id = record.assertion_id();
        if snapshot.get(&id).is_some_and(|row| !owned(&row.record)) {
            return Err(Excluded::Duplicate);
        }
        let meaning =
            evaluate(&record, &mut EvaluationBudget::default()).map_err(|_| Excluded::Conflict)?;
        check_neighborhood(snapshot, &meaning, &[])?;
        Ok(Self {
            fingerprint: meaning.fingerprint(),
            claim,
            id,
            record,
            meaning,
        })
    }
}

pub(crate) fn check_neighborhood(
    snapshot: &Snapshot,
    candidate: &Meaning,
    proofs: &[Meaning],
) -> Result<(), Excluded> {
    let proposed = std::iter::once(candidate).chain(proofs);
    let mut pending = proposed
        .clone()
        .flat_map(|meaning| meaning.left.iter().chain(&meaning.right))
        .map(|i| i.domain.root().clone())
        .collect::<BTreeSet<_>>();
    let mut visited = BTreeSet::new();
    let mut claims = BTreeMap::new();
    while let Some(root) = pending.pop_first() {
        visited.insert(root.clone());
        for (id, row) in snapshot.by_reference(&root, None, usize::MAX) {
            if owned(&row.record) || claims.contains_key(id) {
                continue;
            }
            let existing = row.evaluated();
            if existing.operator.polarity == Polarity::Assert {
                match compare_meanings(candidate, &existing) {
                    Comparison::DuplicateMeaning => return Err(Excluded::Duplicate),
                    Comparison::IncompatibleAlignment | Comparison::OverlappingCoverage => {
                        return Err(Excluded::Conflict);
                    }
                    _ => {}
                }
            }
            pending.extend(
                row.record
                    .statement()
                    .selections()
                    .filter(|s| !visited.contains(&s.root))
                    .map(|s| s.root.clone()),
            );
            claims.insert(id.clone(), (0, existing));
        }
    }
    if !claims.is_empty() {
        let first_generated = claims.len();
        let generated = proposed.clone().map(|meaning| (1, meaning.clone()));
        let resolved = resolve(claims.into_values().chain(generated), 200_000)
            .map_err(|_| Excluded::Conflict)?;
        if resolved.effective[first_generated..]
            .iter()
            .zip(proposed)
            .any(|(effective, original)| effective.as_ref() != Some(original))
        {
            return Err(Excluded::Conflict);
        }
    }
    Ok(())
}
