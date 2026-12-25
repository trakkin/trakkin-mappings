use std::{collections::BTreeMap, num::NonZeroUsize};

use serde::Serialize;
use trakkin_mappings_corpus::Snapshot;
use trakkin_mappings_language::Digest;
use trakkin_mappings_source::{
    projection::{Checker, Finding, FindingKind},
    storage::with_observation_batches,
};

const SAMPLES: usize = 30;
const FINDINGS: usize = 10;

#[derive(Default, Serialize)]
pub struct Verification {
    pub checked: usize,
    pub with_findings: usize,
    pub errors: usize,
    pub findings: BTreeMap<FindingKind, usize>,
    pub samples: BTreeMap<Digest, Vec<Finding>>,
}

/// Checks that everything the mappings select exists in the sources.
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

impl Verification {
    fn record(&mut self, id: &Digest, findings: &[Finding]) {
        self.checked += 1;
        if findings.is_empty() {
            return;
        }
        self.with_findings += 1;
        self.errors += findings.iter().filter(|f| !f.informational()).count();
        for finding in findings {
            *self.findings.entry(finding.kind).or_default() += 1;
        }
        if self.samples.len() < SAMPLES {
            let first = findings.iter().take(FINDINGS).cloned().collect();
            self.samples.insert(id.clone(), first);
        }
    }
}
