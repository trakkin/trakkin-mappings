mod evidence;
mod place;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::json;
use trakkin_mappings_language::{
    Argument, EvaluationBudget, Identifier, NativeRef, Relation, domain_digest, evaluate,
    parse_record,
};
use trakkin_mappings_source::{
    projection::{Checker, Finding, Shape, target_descriptor},
    storage::{Input, with_observation_batches},
};

use crate::{
    Stage,
    cache::{Entry, Kind},
    catalog::{Catalog, Item},
    claim::{self, Claim},
    extent::{Extent, admits},
    patch::Unavailable,
    rules::{Rule, Tier},
    select::Context,
    statement::{axis, quote},
};
use place::{Placement, Segment, place};

const RUN_TOLERANCE: i64 = 7;
const RELATIVES: usize = 16;
const SEGMENT_TOLERANCE: i64 = 1;

const SAMPLES: usize = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Aligned,
    Fitted,
    Incomparable,
    Unavailable,
    Unnumbered,
    Unaligned,
    Ambiguous,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Tally {
    pub count: usize,
    pub samples: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Alignment(BTreeMap<String, BTreeMap<Outcome, Tally>>);

pub(crate) enum Work {
    Run { run: usize, pooled: Vec<usize> },
    Segments { left: usize },
}

pub(crate) struct Job {
    work: Work,
    container: usize,
    target: Identifier,
    tolerance: i64,
    origin: usize,
    related: bool,
}

pub(crate) struct Refined {
    pub alignment: Alignment,
    pub unavailable: Unavailable,
}

impl Alignment {
    fn count(&mut self, kind: &'static str, outcome: Outcome, sample: impl FnOnce() -> String) {
        let tally = self
            .0
            .entry(kind.into())
            .or_default()
            .entry(outcome)
            .or_default();
        tally.count += 1;
        if tally.samples.len() < SAMPLES {
            tally.samples.push(sample());
        }
    }
}

impl Job {
    fn kind(&self) -> &'static str {
        match self.work {
            Work::Run { .. } => "runs",
            Work::Segments { .. } => "segments",
        }
    }

    fn head(&self) -> usize {
        match self.work {
            Work::Run { run, .. } => run,
            Work::Segments { left } => left,
        }
    }

    fn roots(&self, catalog: &Catalog) -> Vec<NativeRef> {
        [self.container, self.head()]
            .map(|index| catalog.rows[index].reference.clone())
            .into()
    }

    fn inputs(&self, checker: &Checker<'_, '_>, catalog: &Catalog) -> Vec<Input> {
        let pooled = match &self.work {
            Work::Run { pooled, .. } => pooled.as_slice(),
            Work::Segments { .. } => &[],
        };
        let levels = [self.container, self.head()].map(|index| {
            let row = &catalog.rows[index];
            (row, coarser(row, &self.target))
        });
        let mut inputs = [self.container, self.head()]
            .iter()
            .chain(pooled)
            .map(|&index| (&catalog.rows[index], &self.target))
            .chain(
                levels
                    .iter()
                    .flat_map(|(row, coarse)| coarse.iter().map(move |target| (*row, target))),
            )
            .filter_map(|(row, target)| checker.structure_inputs(&row.reference, Some(target)))
            .flatten()
            .collect::<Vec<_>>();
        inputs.sort_unstable();
        inputs.dedup();
        inputs
    }

    fn describe(&self, catalog: &Catalog) -> String {
        format!(
            "{} -> {}",
            catalog.rows[self.head()].reference,
            catalog.rows[self.container].reference
        )
    }

    fn key(&self, catalog: &Catalog) -> String {
        let reference = |index: usize| catalog.rows[index].reference.as_str();
        let work = match &self.work {
            Work::Run { run, pooled } => json!({
                "run": reference(*run),
                "pooled": pooled.iter().map(|&i| reference(i)).collect::<Vec<_>>(),
            }),
            Work::Segments { left } => json!({ "segments": reference(*left) }),
        };
        let description = json!({
            "work": work,
            "container": reference(self.container),
            "target": self.target.as_str(),
            "tolerance": self.tolerance,
            "related": self.related,
        });
        domain_digest("trakkin:alignment:v1", description.to_string().as_bytes()).to_string()
    }
}

pub(crate) fn refine(
    context: &Context,
    rule: &Arc<Rule>,
    evidence: Vec<Claim>,
    claims: &mut Vec<Claim>,
) -> Result<Refined> {
    let catalog = context.catalog;
    let (mut origins, rest): (Vec<_>, Vec<_>) = std::mem::take(claims)
        .into_iter()
        .partition(|claim| claim.extent == Extent::Contained);
    *claims = rest;
    let leads = origins.len();
    origins.extend(
        evidence
            .into_iter()
            .filter(|claim| matches!(claim.extent, Extent::Ordinal { .. } | Extent::Whole)),
    );
    claim::order(&mut origins[..leads]);
    claim::order(&mut origins[leads..]);
    let jobs = jobs(catalog, rule, &origins);
    let total = jobs.len();
    context.report(Stage::Aligning, 0, Some(total));
    let mut refined = Refined {
        alignment: Alignment::default(),
        unavailable: Unavailable::default(),
    };
    let mut placed = BTreeSet::new();
    let mut found = Vec::new();
    let mut pending = Vec::new();
    let mut done = 0;
    with_observation_batches(
        context.url,
        context.connections,
        jobs.chunks(16),
        |reader, batch| {
            context.check()?;
            let keys = batch.iter().map(|job| job.key(catalog)).collect::<Vec<_>>();
            let mut cached = context
                .cache
                .lookup::<Placement>(Kind::Alignment, keys.iter().cloned())?;
            let mut checker = Checker::new(reader).pinned(&catalog.pins);
            let mut outcomes = Vec::new();
            let mut fresh = Vec::new();
            for (job, key) in batch.iter().zip(keys) {
                let (placement, checked) = match cached.remove(&key) {
                    Some(placement) => (placement, false),
                    None => {
                        let mut placement = place(&mut checker, catalog, job);
                        let inputs = job.inputs(&checker, catalog);
                        if !catalog.pins.admits_all(&inputs) {
                            placement = Placement::changed(job.roots(catalog));
                        }
                        if placement.unavailable.is_empty()
                            && placement.outcome != Outcome::Unavailable
                        {
                            fresh.push(Entry {
                                kind: Kind::Alignment,
                                key,
                                inputs,
                                value: serde_json::to_value(&placement)?,
                            });
                        }
                        (placement, true)
                    }
                };
                let emitted = emit(catalog, rule, &origins[job.origin], job, &placement);
                if checked {
                    for claim in &emitted {
                        fresh.extend(verified(&mut checker, catalog, claim)?);
                    }
                }
                outcomes.push((placement, emitted));
            }
            Ok((batch, outcomes, fresh))
        },
        |(batch, outcomes, mut fresh)| {
            for (job, (placement, emitted)) in batch.iter().zip(outcomes) {
                refined
                    .alignment
                    .count(job.kind(), placement.outcome, || job.describe(catalog));
                for root in &placement.unavailable {
                    refined
                        .unavailable
                        .structure(root.clone(), Some(job.target.clone()));
                }
                if !emitted.is_empty() && !job.related {
                    placed.insert(job.origin);
                }
                found.extend(emitted);
            }
            pending.append(&mut fresh);
            context.cache.store(&mut pending, false)?;
            done += batch.len();
            context.report(Stage::Aligning, done, Some(total));
            Ok(())
        },
    )?;
    context.cache.store(&mut pending, true)?;
    claims.extend(
        origins
            .into_iter()
            .take(leads)
            .enumerate()
            .filter(|(index, _)| !placed.contains(index))
            .map(|(_, lead)| lead),
    );
    claims.extend(found);
    Ok(refined)
}

fn jobs(catalog: &Catalog, rule: &Rule, claims: &[Claim]) -> Vec<Job> {
    let mut equivalents = BTreeMap::<(usize, &Identifier), BTreeSet<usize>>::new();
    for claim in claims {
        if let Extent::Ordinal { target, .. } = &claim.extent
            && claim.tier == Tier::Commit
        {
            equivalents
                .entry((claim.a, target))
                .or_default()
                .insert(claim.b);
            equivalents
                .entry((claim.b, target))
                .or_default()
                .insert(claim.a);
        }
    }
    let mut seen = BTreeSet::new();
    let mut jobs = Vec::new();
    for (origin, claim) in claims.iter().enumerate() {
        let (left, right) = (&catalog.rows[claim.a], &catalog.rows[claim.b]);
        if !rule.admits(&left.reference, &right.reference) {
            continue;
        }
        let segments = match claim.extent {
            Extent::Contained => false,
            Extent::Whole if left.shape == Shape::Container && right.shape == Shape::Container => {
                true
            }
            _ => continue,
        };
        for (target, left_target) in &left.targets {
            let wanted = if segments {
                Shape::Container
            } else {
                Shape::Run
            };
            let applies = left_target.comparable
                && left_target.shape == wanted
                && right.target(target).is_some_and(|right_target| {
                    right_target.comparable && right_target.shape == Shape::Container
                })
                && left.comparable(right, Some(target));
            if !applies || !seen.insert((claim.a, claim.b, target.clone())) {
                continue;
            }
            let (work, tolerance) = if segments {
                (Work::Segments { left: claim.a }, SEGMENT_TOLERANCE)
            } else {
                let pooled = equivalents
                    .get(&(claim.a, target))
                    .map(|set| set.iter().copied().collect())
                    .unwrap_or_default();
                (
                    Work::Run {
                        run: claim.a,
                        pooled,
                    },
                    RUN_TOLERANCE,
                )
            };
            jobs.push(Job {
                work,
                container: claim.b,
                target: target.clone(),
                tolerance,
                origin,
                related: false,
            });
        }
    }
    let direct = jobs.len();
    for index in 0..direct {
        let Work::Run { run, .. } = jobs[index].work else {
            continue;
        };
        let (container, origin) = (jobs[index].container, jobs[index].origin);
        let target = jobs[index].target.clone();
        if !rule.admits(
            &catalog.rows[run].reference,
            &catalog.rows[container].reference,
        ) {
            continue;
        }
        for relative in relatives(catalog, run, &target) {
            if !seen.insert((relative, container, target.clone())) {
                continue;
            }
            let pooled = equivalents
                .get(&(relative, &target))
                .map(|set| set.iter().copied().collect())
                .unwrap_or_default();
            jobs.push(Job {
                work: Work::Run {
                    run: relative,
                    pooled,
                },
                container,
                target: target.clone(),
                tolerance: RUN_TOLERANCE,
                origin,
                related: true,
            });
        }
    }
    jobs.sort_by(|x, y| (x.container, &x.target).cmp(&(y.container, &y.target)));
    jobs
}

fn relatives(catalog: &Catalog, start: usize, target: &Identifier) -> Vec<usize> {
    let origin = &catalog.rows[start];
    let mut found = BTreeSet::from([start]);
    let mut frontier = vec![start];
    while let Some(index) = frontier.pop() {
        for reference in &catalog.rows[index].sequence {
            let Some(next) = catalog.get(reference) else {
                continue;
            };
            let row = &catalog.rows[next];
            let placeable = row.reference.namespace() == origin.reference.namespace()
                && row.media_class == origin.media_class
                && row.shape == Shape::Run
                && row.target(target).is_some_and(|row_target| {
                    row_target.shape == Shape::Run && row_target.comparable
                });
            if placeable && found.len() <= RELATIVES && found.insert(next) {
                frontier.push(next);
            }
        }
    }
    found.remove(&start);
    found.into_iter().collect()
}

fn coarser(row: &Item, target: &Identifier) -> Vec<Identifier> {
    let names = |target: &str| {
        target_descriptor(&row.reference, &row.kind, target).map(|descriptor| {
            descriptor
                .dimensions
                .iter()
                .map(|(name, _)| *name)
                .collect::<BTreeSet<_>>()
        })
    };
    let Some(finer) = names(target.as_str()) else {
        return Vec::new();
    };
    row.targets
        .iter()
        .map(|(coarse, _)| coarse)
        .filter(|coarse| {
            *coarse != target
                && names(coarse.as_str())
                    .is_some_and(|names| names.len() < finer.len() && names.is_subset(&finer))
        })
        .cloned()
        .collect()
}

fn verified(
    checker: &mut Checker<'_, '_>,
    catalog: &Catalog,
    claim: &Claim,
) -> Result<Option<Entry>> {
    let Ok(record) = parse_record(&claim.text(catalog), Default::default()) else {
        return Ok(None);
    };
    let Ok(meaning) = evaluate(&record, &mut EvaluationBudget::default()) else {
        return Ok(None);
    };
    let findings = checker.check(&record);
    Ok(match checker.inputs(&record) {
        Some(inputs) if !findings.iter().any(Finding::unavailable) => Some(Entry {
            kind: Kind::Verification,
            key: meaning.fingerprint().to_string(),
            inputs,
            value: serde_json::to_value(&findings)?,
        }),
        _ => None,
    })
}

fn emit(
    catalog: &Catalog,
    rule: &Arc<Rule>,
    origin: &Claim,
    job: &Job,
    placement: &Placement,
) -> Vec<Claim> {
    let word = |word: &str| Argument::Identifier(word.parse().expect("evidence identifier"));
    let evidence = |segment: &Segment, translated: bool| {
        std::iter::once(Argument::Identifier(origin.rule.name.clone()))
            .chain(origin.fields.iter().cloned())
            .chain(job.related.then(|| word("related")))
            .chain(segment.fitted.then(|| word("numbering")))
            .chain(translated.then(|| word("translated")))
            .collect::<Arc<[_]>>()
    };
    let mut claims = Vec::new();
    for segment in &placement.segments {
        let (a, tier, left) = match &job.work {
            Work::Segments { left } => {
                let Some(text) = segment.left.clone() else {
                    continue;
                };
                (*left, origin.tier, text)
            }
            Work::Run { run, .. } => {
                let end = (!segment.open).then_some(segment.units);
                let row = &catalog.rows[*run];
                if !row
                    .target(&job.target)
                    .is_some_and(|run_target| admits(run_target, end))
                {
                    continue;
                }
                let tier = if segment.close {
                    Tier::Commit
                } else {
                    origin.tier
                };
                (*run, tier, axis(&row.reference, &job.target, end))
            }
        };
        let identities = segment
            .identities
            .iter()
            .filter(|identity| {
                origin.extent != Extent::Whole
                    || identity.left != quote(catalog.rows[origin.a].reference.as_str())
                    || identity.right != quote(catalog.rows[origin.b].reference.as_str())
            })
            .collect::<Vec<_>>();
        let bundle = (!segment.translations.is_empty() || !identities.is_empty())
            .then(|| Arc::<str>::from(format!("{left} <=> {}", segment.right)));
        let claim = |left: String, right: String, translated: bool, follows: bool| Claim {
            a,
            b: job.container,
            rule: rule.clone(),
            fields: evidence(segment, translated),
            tier,
            confidence: None,
            priority: rule.priority + segment.confidence - i64::from(job.related),
            extent: Extent::Statement {
                left,
                relation: Relation::Eq,
                right,
            },
            bundle: bundle.clone(),
            follows,
        };
        claims.push(claim(left.clone(), segment.right.clone(), false, false));
        for translation in &segment.translations {
            claims.push(claim(
                translation.left.clone(),
                translation.right.clone(),
                true,
                false,
            ));
        }
        for identity in identities {
            claims.push(claim(
                identity.left.clone(),
                identity.right.clone(),
                false,
                true,
            ));
        }
    }
    claims
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;

    #[test]
    fn containment_and_equivalent_containers_become_alignment_jobs() {
        let mut first = item("a://show/1", Shape::Run, Some(12));
        first.sequence = vec!["a://show/2".parse().unwrap()];
        let catalog = Catalog::new(vec![
            first,
            item("b://show/1", Shape::Run, Some(12)),
            item("c://series/1", Shape::Container, Some(24)),
            item("d://series/1", Shape::Container, Some(24)),
            item("a://show/2", Shape::Run, Some(12)),
        ]);
        let claim = |a, b, extent| Claim {
            a,
            b,
            rule: rule("pairs"),
            fields: Arc::from([]),
            tier: Tier::Commit,
            confidence: None,
            priority: 50,
            extent,
            bundle: None,
            follows: false,
        };
        let episode: Identifier = "episode".parse().unwrap();
        let claims = [
            claim(
                0,
                1,
                Extent::Ordinal {
                    target: episode.clone(),
                    end: Some(12),
                },
            ),
            claim(0, 2, Extent::Contained),
            claim(2, 3, Extent::Whole),
            Claim {
                tier: Tier::Propose,
                ..claim(
                    4,
                    1,
                    Extent::Ordinal {
                        target: episode.clone(),
                        end: Some(12),
                    },
                )
            },
        ];
        let jobs = jobs(&catalog, &rule("structure"), &claims);
        let summary = jobs
            .iter()
            .map(|job| match &job.work {
                Work::Run { run, pooled } => {
                    ("run", *run, pooled.clone(), job.container, job.related)
                }
                Work::Segments { left } => {
                    ("segments", *left, Vec::new(), job.container, job.related)
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            [
                ("run", 0, vec![1], 2, false),
                ("run", 4, vec![], 2, true),
                ("segments", 2, vec![], 3, false),
            ]
        );
        assert_eq!(
            jobs.iter().map(|job| job.tolerance).collect::<Vec<_>>(),
            [RUN_TOLERANCE, RUN_TOLERANCE, SEGMENT_TOLERANCE]
        );
        let scoped = Rule {
            name: "structure".parse().unwrap(),
            strategy: crate::rules::Strategy::Align,
            between: Some(["a".parse().unwrap(), "b".parse().unwrap()]),
            score: None,
            priority: 40,
            timeout: std::time::Duration::ZERO,
        };
        assert!(super::jobs(&catalog, &scoped, &claims).is_empty());
    }

    #[test]
    fn translations_and_identities_share_their_placement_bundle() {
        use place::Translation;
        let catalog = Catalog::new(vec![
            item("a://show/1", Shape::Run, Some(2)),
            item("b://series/1", Shape::Container, Some(4)),
        ]);
        let origin = Claim {
            a: 0,
            b: 1,
            rule: rule("match"),
            fields: Arc::from([]),
            tier: Tier::Propose,
            confidence: None,
            priority: 60,
            extent: Extent::Contained,
            bundle: None,
            follows: false,
        };
        let job = Job {
            work: Work::Run {
                run: 0,
                pooled: Vec::new(),
            },
            container: 1,
            target: "episode".parse().unwrap(),
            tolerance: RUN_TOLERANCE,
            origin: 0,
            related: false,
        };
        let placement = Placement {
            outcome: Outcome::Aligned,
            segments: vec![Segment {
                member: Some(0),
                left: None,
                right: "b://series/1 :: episode(order=\"official\", season=\"1\", episode=1..2)"
                    .into(),
                units: 2,
                open: false,
                confidence: 1,
                close: true,
                fitted: false,
                identities: vec![Translation {
                    left: "a://show/1".into(),
                    right: "b://series/1 :: season(order=\"official\", season=1)".into(),
                }],
                translations: vec![Translation {
                    left: "a://show/1 :: episode(episode=1..2)".into(),
                    right:
                        "b://series/1 :: episode(order=\"absolute\", season=\"1\", episode=5..6)"
                            .into(),
                }],
            }],
            unavailable: Vec::new(),
        };
        let claims = emit(&catalog, &rule("structure"), &origin, &job, &placement);
        let words = |claim: &Claim| {
            claim
                .fields
                .iter()
                .map(|argument| match argument {
                    Argument::Identifier(word) => word.to_string(),
                    other => format!("{other:?}"),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(claims.len(), 3);
        assert_eq!(words(&claims[0]), ["match"]);
        assert_eq!(words(&claims[1]), ["match", "translated"]);
        assert_eq!(words(&claims[2]), ["match"]);
        assert!(
            claims[0].bundle.is_some()
                && claims.iter().all(|claim| claim.bundle == claims[0].bundle)
        );
        assert!(
            claims
                .iter()
                .all(|claim| claim.tier == Tier::Commit && claim.priority == claims[0].priority)
        );
    }
}
