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
    storage::with_observation_batches,
};

use crate::{catalog::Catalog, claim::Claim, statement::owned};

#[derive(Clone, Default, serde::Deserialize, Serialize)]
pub struct Verification {
    pub checked: usize,
    pub with_findings: usize,
    pub errors: usize,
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

impl Verification {
    pub(crate) fn record(&mut self, id: &Digest, findings: &[Finding]) {
        self.checked += 1;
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
                report.record(id, &findings);
            }
            Ok(())
        },
    )?;
    Ok(report)
}

impl Mapping {
    pub fn resolve(catalog: &Catalog, snapshot: &Snapshot, claim: Claim) -> Option<Self> {
        let record = parse_record(&claim.text(catalog), Default::default()).ok()?;
        let id = record.assertion_id();
        if snapshot.get(&id).is_some_and(|row| !owned(&row.record)) {
            return None;
        }
        let meaning = evaluate(&record, &mut EvaluationBudget::default()).ok()?;
        fits(snapshot, &meaning).then(|| Self {
            fingerprint: meaning.fingerprint(),
            claim,
            id,
            record,
            meaning,
        })
    }
}

fn fits(snapshot: &Snapshot, candidate: &Meaning) -> bool {
    let mut pending = candidate
        .left
        .iter()
        .chain(&candidate.right)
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
            if existing.operator.polarity == Polarity::Assert
                && matches!(
                    compare_meanings(candidate, &existing),
                    Comparison::DuplicateMeaning
                        | Comparison::IncompatibleAlignment
                        | Comparison::OverlappingCoverage
                )
            {
                return false;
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
    if claims.is_empty() {
        return true;
    }
    let generated = std::iter::once((1, candidate.clone()));
    resolve(claims.into_values().chain(generated), 200_000)
        .is_ok_and(|resolved| resolved.effective.last() == Some(&Some(candidate.clone())))
}
