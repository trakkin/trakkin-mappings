use std::{
    collections::{BTreeMap, HashMap, HashSet},
    num::NonZeroUsize,
    sync::Arc,
};

use anyhow::{Result, ensure};
use tokio_util::sync::CancellationToken;
use trakkin_mappings_corpus::Snapshot;
use trakkin_mappings_language::{Digest, Interval, Meaning, NativeRef, Polarity, Relation};
use trakkin_mappings_source::{
    projection::{Checker, Finding},
    storage::with_observation_batches,
};

use crate::{
    Accepted, Progress, Stage,
    cache::{Cache, Entry, Kind},
    catalog::Catalog,
    claim::{self, Claim},
    extent::Extent,
    patch::Unavailable,
    rules::Tier,
    statement::owned,
    verify::{Excluded, Freshness, Mapping, Verification},
};

const BATCH: usize = 64;

pub(crate) struct Context<'a> {
    pub url: &'a str,
    pub connections: NonZeroUsize,
    pub cache: &'a Cache,
    pub catalog: &'a Catalog,
    pub snapshot: &'a Snapshot,
    pub progress: &'a (dyn Fn(Progress) + Sync),
    pub cancel: &'a CancellationToken,
}

pub(crate) struct Discovered {
    pub id: Digest,
    pub meaning: Digest,
    pub text: String,
    pub left: NativeRef,
    pub right: NativeRef,
    pub rule: String,
    pub tier: Tier,
    pub confidence: Option<i64>,
    pub priority: i64,
    pub group: usize,
    pub endpoints: Vec<NativeRef>,
}

#[derive(Default)]
pub(crate) struct Selection {
    pub mappings: Vec<Discovered>,
    pub accepted: BTreeMap<String, Accepted>,
    pub verified: Verification,
    pub unavailable: Unavailable,
    evidence: Vec<(usize, Claim)>,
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
    owners: Vec<Vec<usize>>,
    admitted: HashSet<Digest>,
    bundle: Option<Bundle>,
}

struct Bundle {
    key: Arc<str>,
    members: Vec<Mapping>,
    vetoed: bool,
}

impl Context<'_> {
    pub fn check(&self) -> Result<()> {
        ensure!(!self.cancel.is_cancelled(), "Job cancelled");
        Ok(())
    }

    pub fn report(&self, stage: Stage, done: usize, total: Option<usize>) {
        (self.progress)(Progress {
            stage,
            rule: None,
            done,
            total,
        });
    }
}

impl Selection {
    pub fn evidence(self) -> Vec<Claim> {
        self.evidence
            .into_iter()
            .map(|(index, mut claim)| {
                claim.tier = self.mappings[index].tier;
                claim
            })
            .collect()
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

pub(crate) fn endpoints(mapping: &Discovered) -> impl Iterator<Item = &NativeRef> {
    [&mapping.left, &mapping.right]
        .into_iter()
        .chain(&mapping.endpoints)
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
    let mut pending = Vec::new();
    with_observation_batches(
        context.url,
        context.connections,
        batches,
        |reader, batch| {
            context.check()?;
            let size = batch.len();
            let resolved = batch
                .into_iter()
                .map(|claim| {
                    (
                        claim.bundle.clone(),
                        Mapping::resolve(catalog, context.snapshot, claim),
                    )
                })
                .collect::<Vec<_>>();
            let mappings = || {
                resolved
                    .iter()
                    .filter_map(|(_, mapping)| mapping.as_ref().ok())
            };
            let mut cached = context.cache.lookup::<Vec<Finding>>(
                Kind::Verification,
                mappings().map(|mapping| mapping.fingerprint.to_string()),
            )?;
            let mut checker = Checker::new(reader).pinned(pins);
            checker.prefetch(
                mappings()
                    .filter(|mapping| !cached.contains_key(&mapping.fingerprint.to_string()))
                    .map(|mapping| &mapping.record),
            )?;
            let checked = resolved
                .into_iter()
                .map(|(bundle, mapping)| {
                    let checked = mapping.map(|mapping| {
                        if let Some(findings) = cached.remove(&mapping.fingerprint.to_string()) {
                            return (mapping, findings, Freshness::Cached);
                        }
                        let findings = checker.check(&mapping.record);
                        let freshness = match checker.inputs(&mapping.record) {
                            Some(inputs) if !findings.iter().any(Finding::unavailable) => {
                                Freshness::Fresh(inputs)
                            }
                            _ => Freshness::Uncacheable,
                        };
                        (mapping, findings, freshness)
                    });
                    (bundle, checked)
                })
                .collect::<Vec<_>>();
            Ok((size, checked))
        },
        |(size, results)| {
            for (bundle, result) in results {
                let member = match result {
                    Err(excluded) => Err(excluded),
                    Ok((mapping, findings, freshness)) => {
                        let first = checked.insert(mapping.fingerprint.clone());
                        if first {
                            selection.verified.record(
                                &mapping.id,
                                &findings,
                                freshness == Freshness::Cached,
                            );
                            for finding in findings.iter().filter(|finding| finding.unavailable()) {
                                selection
                                    .unavailable
                                    .structure(finding.reference.clone(), finding.target.clone());
                            }
                        }
                        if let Freshness::Fresh(inputs) = freshness
                            && first
                        {
                            pending.push(Entry {
                                kind: Kind::Verification,
                                key: mapping.fingerprint.to_string(),
                                inputs,
                                value: serde_json::to_value(&findings)?,
                            });
                        }
                        if findings.iter().all(Finding::informational) {
                            Ok(mapping)
                        } else {
                            Err(Excluded::Conflict)
                        }
                    }
                };
                admission.offer(&mut selection, catalog, bundle, member);
            }
            context.cache.store(&mut pending, false)?;
            verified += size;
            context.report(Stage::Verifying, verified, Some(total));
            Ok(())
        },
    )?;
    admission.flush(&mut selection, catalog);
    context.cache.store(&mut pending, true)?;
    Ok(selection)
}

impl Admission {
    fn offer(
        &mut self,
        selection: &mut Selection,
        catalog: &Catalog,
        key: Option<Arc<str>>,
        member: Result<Mapping, Excluded>,
    ) {
        let Some(key) = key else {
            self.flush(selection, catalog);
            if let Ok(mapping) = member {
                self.admit(selection, catalog, vec![mapping]);
            }
            return;
        };
        if self.bundle.as_ref().is_some_and(|bundle| bundle.key != key) {
            self.flush(selection, catalog);
        }
        let bundle = self.bundle.get_or_insert_with(|| Bundle {
            key,
            members: Vec::new(),
            vetoed: false,
        });
        match member {
            Ok(mapping) => bundle.members.push(mapping),
            Err(Excluded::Duplicate) => {}
            Err(Excluded::Conflict) => bundle.vetoed = true,
        }
    }

    fn flush(&mut self, selection: &mut Selection, catalog: &Catalog) {
        if let Some(bundle) = self.bundle.take()
            && !bundle.vetoed
            && !bundle.members.is_empty()
        {
            self.admit(selection, catalog, bundle.members);
        }
    }

    fn admit(&mut self, selection: &mut Selection, catalog: &Catalog, mut members: Vec<Mapping>) {
        let mut seen = HashSet::new();
        members.retain(|mapping| {
            !self.admitted.contains(&mapping.fingerprint)
                && seen.insert(mapping.fingerprint.clone())
        });
        let (follows, mut members): (Vec<_>, Vec<_>) = members
            .into_iter()
            .partition(|mapping| mapping.claim.follows);
        let sides = members
            .iter()
            .map(|mapping| Occupancy::sides(catalog, &mapping.meaning))
            .collect::<Vec<_>>();
        members.extend(follows.into_iter().filter(|mapping| {
            self.occupancy
                .blockers(&Occupancy::sides(catalog, &mapping.meaning))
                .iter()
                .all(Option::is_some)
        }));
        let fresh = members
            .iter()
            .map(|mapping| mapping.fingerprint.clone())
            .collect::<Vec<_>>();
        let Some(head) = members.first() else {
            return;
        };
        let claim = &head.claim;
        let rank = (
            claim.rule.name.to_string(),
            claim.published(),
            claim.extent.specificity(),
            claim.priority,
        );
        let blockers = sides
            .iter()
            .flat_map(|sides| self.occupancy.blockers(sides))
            .collect::<Vec<_>>();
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
                for &index in &self.owners[owner] {
                    selection.mappings[index].tier = Tier::Propose;
                }
            }
        }
        self.occupancy
            .occupy(sides.into_iter().flatten().collect(), rank);
        self.admitted.extend(fresh);
        let first = selection.mappings.len();
        self.owners.push((first..first + members.len()).collect());
        for mapping in members {
            let claim = &mapping.claim;
            if !matches!(claim.extent, Extent::Statement { .. }) {
                selection
                    .evidence
                    .push((selection.mappings.len(), claim.clone()));
            }
            let left = catalog.rows[claim.a].reference.clone();
            let right = catalog.rows[claim.b].reference.clone();
            let (a, b) = (left.namespace(), right.namespace());
            let accepted = selection
                .accepted
                .entry(format!(
                    "{} {} \u{2194} {}",
                    claim.rule.name,
                    a.min(b),
                    a.max(b)
                ))
                .or_default();
            accepted
                .record(&mapping.id, || Ok(mapping.record.authored_statement()))
                .expect("validated mapping");
            selection.mappings.push(Discovered {
                meaning: mapping.fingerprint,
                text: mapping.record.format(),
                rule: claim.rule.name.to_string(),
                tier,
                confidence: claim.confidence,
                priority: claim.priority,
                group: first,
                endpoints: mapping
                    .record
                    .statement()
                    .selections()
                    .filter(|s| s.root != left && s.root != right)
                    .map(|s| s.root.clone())
                    .collect(),
                id: mapping.id,
                left,
                right,
            });
        }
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
    fn placements_and_their_translations_are_accepted_together() {
        let catalog = Catalog::new(vec![
            item("a://show/1", Shape::Run, Some(2)),
            item("a://show/2", Shape::Run, Some(2)),
            item("b://series/1", Shape::Container, Some(8)),
            item("a://show/3", Shape::Run, Some(2)),
        ]);
        let mapping = |rule_name: &str, a: usize, left: &str, right: &str| {
            let claim = Claim {
                a,
                b: 2,
                rule: rule(rule_name),
                fields: Arc::from([]),
                tier: Tier::Commit,
                confidence: None,
                priority: 40,
                extent: Extent::Statement {
                    left: left.to_owned(),
                    relation: trakkin_mappings_language::Relation::Eq,
                    right: right.to_owned(),
                },
                bundle: None,
                follows: false,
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
        let show = |n: usize| format!("\"a://show/{n}\" :: episode(episode=1..2)");
        let series = |order: &str, season: &str| {
            format!(
                "\"b://series/1\" :: episode(episode=1..2, order=\"{order}\", season=\"{season}\")"
            )
        };
        let mut selection = Selection::default();
        let mut admission = Admission::default();
        admission.admit(
            &mut selection,
            &catalog,
            vec![mapping("match", 1, &show(2), &series("dvd", "1"))],
        );
        let key = |key: &str| Some(Arc::<str>::from(key));
        let mut offer = |key, member| admission.offer(&mut selection, &catalog, key, member);
        offer(
            key("blocked"),
            Ok(mapping("structure", 0, &show(1), &series("official", "1"))),
        );
        offer(
            key("blocked"),
            Ok(mapping("structure", 0, &show(1), &series("dvd", "1"))),
        );
        offer(
            key("vetoed"),
            Ok(mapping("structure", 0, &show(1), &series("official", "3"))),
        );
        offer(key("vetoed"), Err(Excluded::Conflict));
        offer(
            key("revived"),
            Ok(mapping("structure", 3, &show(3), &series("official", "3"))),
        );
        offer(
            None,
            Ok(mapping("structure", 3, &show(3), &series("official", "3"))),
        );
        offer(
            key("accepted"),
            Ok(mapping("structure", 0, &show(1), &series("official", "2"))),
        );
        offer(key("accepted"), Err(Excluded::Duplicate));
        offer(
            key("accepted"),
            Ok(mapping("structure", 0, &show(1), &series("dvd", "2"))),
        );
        admission.flush(&mut selection, &catalog);
        assert_eq!(
            selection
                .mappings
                .iter()
                .map(|mapping| (
                    mapping.rule.as_str(),
                    mapping.tier,
                    mapping.text.contains("dvd")
                ))
                .collect::<Vec<_>>(),
            [
                ("match", Tier::Commit, true),
                ("structure", Tier::Commit, false),
                ("structure", Tier::Commit, false),
                ("structure", Tier::Commit, true),
            ]
        );
        assert!(
            selection.mappings[1].text.contains("a://show/3"),
            "{}",
            selection.mappings[1].text
        );
        for order in [[1, 2], [2, 1]] {
            let mut admission = Admission::default();
            let mut tied = Selection::default();
            for n in order {
                admission.admit(
                    &mut tied,
                    &catalog,
                    vec![
                        mapping("structure", n - 1, &show(n), &series("official", "1")),
                        mapping("structure", n - 1, &show(n), &series("dvd", "1")),
                    ],
                );
            }
            assert_eq!(tied.mappings.len(), 4);
            assert!(tied.mappings.iter().all(|m| m.tier == Tier::Propose));
            assert_eq!(tied.mappings[0].group, tied.mappings[1].group);
            assert_ne!(tied.mappings[0].group, tied.mappings[2].group);
        }
        let lead = Claim {
            extent: Extent::Contained,
            ..mapping("match", 0, &show(1), &series("official", "1")).claim
        };
        assert_eq!((lead.tier, lead.published()), (Tier::Commit, Tier::Propose));
    }

    #[test]
    fn identities_follow_their_placement_and_yield_only_to_people() {
        let catalog = Catalog::new(vec![
            item("a://show/1", Shape::Run, Some(2)),
            item("b://series/1", Shape::Container, Some(8)),
            item("b://film/1", Shape::Single, None),
            item("a://show/2", Shape::Run, Some(2)),
        ]);
        let mapping = |a: usize, b: usize, left: &str, right: &str, follows: bool| {
            let claim = Claim {
                a,
                b,
                rule: rule("structure"),
                fields: Arc::from([]),
                tier: Tier::Commit,
                confidence: None,
                priority: 40,
                extent: Extent::Statement {
                    left: left.to_owned(),
                    relation: trakkin_mappings_language::Relation::Eq,
                    right: right.to_owned(),
                },
                bundle: None,
                follows,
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
        let season = |n: u32| format!("\"b://series/1\" :: season(order=\"official\", season={n})");
        let episodes = |n: u32| {
            format!("\"b://series/1\" :: episode(order=\"official\", season=\"{n}\", episode=1..2)")
        };
        let mut selection = Selection::default();
        let mut admission = Admission::default();
        let human = Occupancy::sides(
            &catalog,
            &meaning(&format!("\"a://show/2\" <=> {}", season(2))),
        );
        for (key, intervals) in human {
            admission
                .occupancy
                .spans
                .entry(key)
                .or_default()
                .extend(intervals.into_iter().map(|interval| (interval, None)));
        }
        admission.admit(
            &mut selection,
            &catalog,
            vec![mapping(0, 2, "\"a://show/1\"", "\"b://film/1\"", false)],
        );
        admission.admit(
            &mut selection,
            &catalog,
            vec![
                mapping(
                    0,
                    1,
                    "\"a://show/1\" :: episode(episode=1..2)",
                    &episodes(1),
                    false,
                ),
                mapping(0, 1, "\"a://show/1\"", &season(1), true),
            ],
        );
        admission.admit(
            &mut selection,
            &catalog,
            vec![
                mapping(
                    3,
                    1,
                    "\"a://show/2\" :: episode(episode=1..2)",
                    &episodes(3),
                    false,
                ),
                mapping(3, 1, "\"a://show/2\"", &season(2), true),
            ],
        );
        admission.admit(
            &mut selection,
            &catalog,
            vec![mapping(0, 2, "\"a://show/1\"", "\"b://film/1\"", false)],
        );
        assert_eq!(
            selection
                .mappings
                .iter()
                .map(|mapping| (mapping.text.trim().rsplit('\n').next().unwrap().to_owned(), mapping.tier))
                .collect::<Vec<_>>(),
            [
                ("a://show/1 <=> b://film/1".to_owned(), Tier::Commit),
                (
                    "a://show/1 :: episode(episode=1..2) <=> b://series/1 :: episode(episode=1..2, order=official, season=1)".to_owned(),
                    Tier::Commit
                ),
                ("a://show/1 <=> b://series/1 :: season(order=official, season=1)".to_owned(), Tier::Commit),
                (
                    "a://show/2 :: episode(episode=1..2) <=> b://series/1 :: episode(episode=1..2, order=official, season=3)".to_owned(),
                    Tier::Commit
                ),
            ]
        );
    }
}
