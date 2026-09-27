use std::collections::BTreeMap;

use serde::Serialize;
use trakkin_mappings_corpus::Snapshot;

use crate::{
    catalog::Catalog,
    rules::{
        Tier,
        engine::{Pair, RuleRun},
    },
};

const SAMPLES: usize = 3;

#[derive(Default, Serialize)]
pub struct Candidates {
    pub count: usize,
    pub samples: Vec<Pair>,
}

#[derive(Serialize)]
pub struct RuleStats {
    pub candidates: usize,
    pub proposed: usize,
    pub seconds: f64,
}

#[derive(Serialize)]
pub struct Report {
    pub base: String,
    pub items: usize,
    pub candidates: BTreeMap<String, Candidates>,
    pub rules: BTreeMap<String, RuleStats>,
    pub pins: BTreeMap<String, i64>,
}

impl RuleStats {
    fn new(run: &RuleRun) -> Self {
        Self {
            candidates: run.pairs.len(),
            proposed: run
                .pairs
                .iter()
                .filter(|pair| pair.tier == Tier::Propose)
                .count(),
            seconds: run.elapsed.as_secs_f64(),
        }
    }
}

impl Report {
    pub(crate) fn new(runs: Vec<RuleRun>, snapshot: &Snapshot, catalog: &Catalog) -> Self {
        let mut candidates = BTreeMap::<_, Candidates>::new();
        let mut rules = BTreeMap::new();
        for run in runs {
            let name = run.rule.name.to_string();
            rules.insert(name.clone(), RuleStats::new(&run));
            for pair in run.pairs {
                let (a, b) = (pair.left.namespace(), pair.right.namespace());
                let found = candidates
                    .entry(format!("{name} {a} \u{2194} {b}"))
                    .or_default();
                found.count += 1;
                if found.samples.len() < SAMPLES {
                    found.samples.push(pair);
                }
            }
        }
        Self {
            base: snapshot.commit().to_string(),
            items: catalog.items,
            candidates,
            rules,
            pins: catalog.pins.revisions().clone(),
        }
    }
}
