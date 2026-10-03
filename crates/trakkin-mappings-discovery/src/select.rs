use std::{
    collections::{BTreeMap, HashMap, HashSet},
    num::NonZeroUsize,
};

use anyhow::Result;
use trakkin_mappings_corpus::Snapshot;
use trakkin_mappings_language::{Digest, Interval, Meaning, NativeRef, Polarity, Relation};
use trakkin_mappings_source::{
    projection::{Checker, Finding},
    storage::with_observation_batches,
};

use crate::{
    Accepted, Progress, Stage,
    catalog::Catalog,
    claim::{self, Claim},
    patch::Unavailable,
    rules::Tier,
    statement::owned,
    verify::{Mapping, Verification},
};

const BATCH: usize = 64;

pub(crate) struct Context<'a> {
    pub url: &'a str,
    pub connections: NonZeroUsize,
    pub catalog: &'a Catalog,
    pub snapshot: &'a Snapshot,
    pub progress: &'a (dyn Fn(Progress) + Sync),
}

pub(crate) struct Discovered {
    pub id: Digest,
    pub text: String,
    pub left: NativeRef,
    pub right: NativeRef,
    pub tier: Tier,
}

#[derive(Default)]
pub(crate) struct Selection {
    pub mappings: Vec<Discovered>,
    pub accepted: BTreeMap<String, Accepted>,
    pub verified: Verification,
    pub unavailable: Unavailable,
}

type Rank = (String, Tier, u8, i64);

type Side = (usize, String);

type Sides = Vec<(Side, Vec<Interval>)>;

#[derive(Default)]
pub(crate) struct Occupancy {
    spans: HashMap<Side, Vec<(Interval, Option<usize>)>>,
    ranks: Vec<Rank>,
}

#[derive(Default)]
struct Admission {
    occupancy: Occupancy,
    admitted: HashSet<Digest>,
}

impl Context<'_> {
    pub fn report(&self, stage: Stage, done: usize, total: Option<usize>) {
        (self.progress)(Progress {
            stage,
            rule: None,
            done,
            total,
        });
    }
}

impl Occupancy {
    fn sides(catalog: &Catalog, meaning: &Meaning) -> Sides {
        let mut sides = Vec::new();
        let directions = match meaning.operator.relation {
            Relation::Eq => [
                Some((&meaning.left, &meaning.right)),
                Some((&meaning.right, &meaning.left)),
            ],
            Relation::Implies => [Some((&meaning.left, &meaning.right)), None],
        };
        for (own, other) in directions.into_iter().flatten() {
            let namespaces = other
                .iter()
                .map(|interval| interval.domain.root().namespace().to_owned())
                .collect::<std::collections::BTreeSet<_>>();
            let mut roots = BTreeMap::<&NativeRef, Vec<Interval>>::new();
            for interval in own {
                roots
                    .entry(interval.domain.root())
                    .or_default()
                    .push(interval.clone());
            }
            for (root, intervals) in roots {
                let Some(item) = catalog.get(root) else {
                    continue;
                };
                for namespace in namespaces.iter().filter(|n| *n != root.namespace()) {
                    sides.push(((item, namespace.clone()), intervals.clone()));
                }
            }
        }
        sides
    }

    pub(crate) fn reserve(&mut self, catalog: &Catalog, meaning: &Meaning) {
        for (key, intervals) in Self::sides(catalog, meaning) {
            self.spans
                .entry(key)
                .or_default()
                .extend(intervals.into_iter().map(|interval| (interval, None)));
        }
    }

    pub(crate) fn competes(&self, catalog: &Catalog, meaning: &Meaning) -> bool {
        !self.blockers(&Self::sides(catalog, meaning)).is_empty()
    }

    fn seed(&mut self, catalog: &Catalog, snapshot: &Snapshot) {
        for (_, assertion) in snapshot.assertions(None, usize::MAX) {
            if owned(&assertion.record)
                || assertion.record.statement().operator.polarity != Polarity::Assert
            {
                continue;
            }
            self.reserve(catalog, &assertion.evaluated());
        }
    }

    fn blockers(&self, sides: &Sides) -> Vec<Option<usize>> {
        let mut found = Vec::new();
        for (key, intervals) in sides {
            for (span, owner) in self.spans.get(key).into_iter().flatten() {
                if intervals.iter().any(|interval| interval.overlaps(span)) {
                    found.push(*owner);
                }
            }
        }
        found
    }

    fn occupy(&mut self, sides: Sides, rank: Rank) {
        let owner = self.ranks.len();
        self.ranks.push(rank);
        for (key, intervals) in sides {
            let spans = self.spans.entry(key).or_default();
            spans.extend(
                intervals
                    .into_iter()
                    .map(|interval| (interval, Some(owner))),
            );
        }
    }
}

pub(crate) fn select(context: &Context, mut claims: Vec<Claim>) -> Result<Selection> {
    let catalog = context.catalog;
    let mut selection = Selection::default();
    for root in &catalog.deferred {
        selection.unavailable.record(root.clone());
    }
    claim::order(&mut claims);
    let total = claims.len();
    context.report(Stage::Verifying, 0, Some(total));
    let mut admission = Admission::default();
    admission.occupancy.seed(catalog, context.snapshot);
    let mut checked = HashSet::new();
    let mut candidates = claims.into_iter();
    let batches = std::iter::from_fn(|| {
        let batch = candidates.by_ref().take(BATCH).collect::<Vec<_>>();
        (!batch.is_empty()).then_some(batch)
    });
    let pins = &catalog.pins;
    let mut verified = 0;
    with_observation_batches(
        context.url,
        context.connections,
        batches,
        |reader, batch| {
            let size = batch.len();
            let resolved = batch
                .into_iter()
                .filter_map(|claim| Mapping::resolve(catalog, context.snapshot, claim))
                .collect::<Vec<_>>();
            let mut checker = Checker::new(reader).pinned(pins);
            checker.prefetch(resolved.iter().map(|mapping| &mapping.record))?;
            let checked = resolved
                .into_iter()
                .map(|mapping| {
                    let findings = checker.check(&mapping.record);
                    (mapping, findings)
                })
                .collect::<Vec<_>>();
            Ok((size, checked))
        },
        |(size, results)| {
            for (mapping, findings) in results {
                if checked.insert(mapping.fingerprint.clone()) {
                    selection.verified.record(&mapping.id, &findings);
                    for finding in findings.iter().filter(|finding| finding.unavailable()) {
                        selection
                            .unavailable
                            .structure(finding.reference.clone(), finding.target.clone());
                    }
                }
                if findings.iter().all(Finding::informational) {
                    admission.admit(&mut selection, catalog, mapping);
                }
            }
            verified += size;
            context.report(Stage::Verifying, verified, Some(total));
            Ok(())
        },
    )?;
    Ok(selection)
}

impl Admission {
    fn admit(&mut self, selection: &mut Selection, catalog: &Catalog, mapping: Mapping) {
        if self.admitted.contains(&mapping.fingerprint) {
            return;
        }
        let sides = Occupancy::sides(catalog, &mapping.meaning);
        let claim = &mapping.claim;
        let rank = (
            claim.rule.name.to_string(),
            claim.published(),
            claim.extent.specificity(),
            claim.rule.priority,
        );
        let blockers = self.occupancy.blockers(&sides);
        let mut tier = claim.published();
        if !blockers.is_empty() {
            if !blockers
                .iter()
                .all(|owner| owner.map(|owner| &self.occupancy.ranks[owner]) == Some(&rank))
            {
                return;
            }
            tier = Tier::Propose;
            for owner in blockers.into_iter().flatten() {
                selection.mappings[owner].tier = Tier::Propose;
            }
        }
        self.occupancy.occupy(sides, rank);
        self.admitted.insert(mapping.fingerprint);
        let left = catalog.rows[claim.a].reference.clone();
        let right = catalog.rows[claim.b].reference.clone();
        let (a, b) = (left.namespace(), right.namespace());
        selection
            .accepted
            .entry(format!(
                "{} {} \u{2194} {}",
                claim.rule.name,
                a.min(b),
                a.max(b)
            ))
            .or_default()
            .record(&mapping.id, || Ok(mapping.record.authored_statement()))
            .expect("validated mapping");
        selection.mappings.push(Discovered {
            text: mapping.record.format(),
            tier,
            id: mapping.id,
            left,
            right,
        });
    }
}

#[cfg(test)]
mod tests {
    use trakkin_mappings_language::{EvaluationBudget, evaluate, parse_record};
    use trakkin_mappings_source::projection::Shape;

    use super::*;
    use crate::testing::*;

    fn meaning(text: &str) -> Meaning {
        let record = parse_record(text, Default::default()).unwrap();
        evaluate(&record, &mut EvaluationBudget::default()).unwrap()
    }

    #[test]
    fn claims_conflict_only_where_their_content_overlaps() {
        let catalog = Catalog::new(vec![
            item("a://show/1", Shape::Run, Some(12)),
            item("a://show/2", Shape::Run, Some(12)),
            item("b://series/1", Shape::Container, Some(24)),
            item("c://film/1", Shape::Single, None),
            item("c://film/2", Shape::Single, None),
            item("d://film/1", Shape::Single, None),
        ]);
        let mut occupancy = Occupancy::default();
        let rank = |rule: &str| (rule.to_owned(), Tier::Commit, 3, 50);
        let first = Occupancy::sides(
            &catalog,
            &meaning(
                "a://show/1 :: episode(episode=1..12) <=> b://series/1 :: episode(season=\"1\", episode=1..12)",
            ),
        );
        assert!(occupancy.blockers(&first).is_empty());
        occupancy.occupy(first, rank("structure"));
        let second = Occupancy::sides(
            &catalog,
            &meaning(
                "a://show/2 :: episode(episode=1..12) <=> b://series/1 :: episode(season=\"2\", episode=1..12)",
            ),
        );
        assert!(occupancy.blockers(&second).is_empty());
        let duplicate = Occupancy::sides(
            &catalog,
            &meaning(
                "a://show/2 :: episode(episode=1..12) <=> b://series/1 :: episode(season=\"1\", episode=1..12)",
            ),
        );
        assert_eq!(occupancy.blockers(&duplicate), [Some(0)]);
        occupancy.occupy(
            Occupancy::sides(&catalog, &meaning("c://film/1 <=> d://film/1")),
            rank("match"),
        );
        let rival = Occupancy::sides(&catalog, &meaning("c://film/2 <=> d://film/1"));
        assert_eq!(occupancy.blockers(&rival), [Some(1)]);
        assert_eq!(occupancy.ranks[1], rank("match"));
        occupancy.occupy(
            Occupancy::sides(&catalog, &meaning("a://show/1 => b://series/1")),
            rank("match"),
        );
        let sibling = Occupancy::sides(&catalog, &meaning("a://show/2 => b://series/1"));
        assert!(occupancy.blockers(&sibling).is_empty());
    }

    #[test]
    fn equal_rivals_are_proposed_and_weaker_ones_are_left_out() {
        let catalog = Catalog::new(vec![
            item("a://film/1", Shape::Single, None),
            item("a://film/2", Shape::Single, None),
            item("b://film/1", Shape::Single, None),
            item("b://film/2", Shape::Single, None),
        ]);
        let mapping = |rule_name: &str, a: usize, b: usize| {
            let claim = Claim {
                a,
                b,
                rule: rule(rule_name),
                fields: std::sync::Arc::from([]),
                tier: Tier::Commit,
                extent: crate::extent::Extent::Whole,
            };
            let record = parse_record(&claim.text(&catalog), Default::default()).unwrap();
            let meaning = evaluate(&record, &mut EvaluationBudget::default()).unwrap();
            Mapping {
                id: record.assertion_id(),
                fingerprint: meaning.fingerprint(),
                claim,
                record,
                meaning,
            }
        };
        let mut selection = Selection::default();
        let mut admission = Admission::default();
        for (rule, a, b) in [
            ("identifier", 0, 2),
            ("match", 1, 2),
            ("match", 1, 3),
            ("match", 1, 3),
        ] {
            admission.admit(&mut selection, &catalog, mapping(rule, a, b));
        }
        let tiers = |selection: &Selection| {
            selection
                .mappings
                .iter()
                .map(|mapping| (mapping.left.to_string(), mapping.tier))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            tiers(&selection),
            [
                ("a://film/1".to_owned(), Tier::Commit),
                ("a://film/2".to_owned(), Tier::Commit)
            ]
        );
        let mut selection = Selection::default();
        let mut admission = Admission::default();
        for a in [0, 1] {
            admission.admit(&mut selection, &catalog, mapping("match", a, 2));
        }
        assert_eq!(
            tiers(&selection),
            [
                ("a://film/1".to_owned(), Tier::Propose),
                ("a://film/2".to_owned(), Tier::Propose)
            ]
        );
    }
}
