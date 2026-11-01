use serde::Serialize;
use trakkin_mappings_source::projection::Shape;

use crate::{
    catalog::Catalog,
    claim::Claim,
    extent::{self, Extent},
    rules::{
        Tier,
        engine::{Pair, RuleRun},
    },
};

#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, Serialize)]
pub struct RuleStats {
    pub candidates: usize,
    pub proposed: usize,
    pub outside_catalog: usize,
    pub incomparable: usize,
    pub claims: usize,
    pub seconds: f64,
}

pub(crate) enum Outcome {
    Claimed(Vec<Claim>),
    Incomparable,
    OutsideCatalog,
}

pub(crate) fn claim(catalog: &Catalog, run: &RuleRun, pair: &Pair) -> Outcome {
    let (Some(a), Some(b)) = (catalog.get(&pair.left), catalog.get(&pair.right)) else {
        return Outcome::OutsideCatalog;
    };
    let claim = |a, b, extent| Claim {
        a,
        b,
        rule: run.rule.clone(),
        fields: pair.fields.clone(),
        tier: pair.tier,
        confidence: pair.confidence,
        priority: run.rule.priority,
        extent,
        bundle: None,
        follows: false,
    };
    let (low, high) = (a.min(b), a.max(b));
    let extents = extent::between(&catalog.rows[low], &catalog.rows[high]);
    if !extents.is_empty() {
        return Outcome::Claimed(
            extents
                .into_iter()
                .map(|extent| claim(low, high, extent))
                .collect(),
        );
    }
    let contained = [(a, b), (b, a)].into_iter().find(|&(part, whole)| {
        let (part, whole) = (&catalog.rows[part], &catalog.rows[whole]);
        part.shape == Shape::Run
            && whole.shape == Shape::Container
            && part.comparable(whole, None)
            && part.targets.iter().any(|(target, part_target)| {
                part_target.shape == Shape::Run
                    && whole
                        .target(target)
                        .is_some_and(|whole_target| whole_target.shape == Shape::Container)
                    && part.comparable(whole, Some(target))
            })
    });
    match contained {
        Some((part, whole)) => Outcome::Claimed(vec![claim(part, whole, Extent::Contained)]),
        None => Outcome::Incomparable,
    }
}

pub(crate) fn claims(catalog: &Catalog, run: &RuleRun) -> (Vec<Claim>, RuleStats) {
    let mut stats = RuleStats {
        candidates: run.pairs.len(),
        proposed: run
            .pairs
            .iter()
            .filter(|pair| pair.tier == Tier::Propose)
            .count(),
        seconds: run.elapsed.as_secs_f64(),
        ..RuleStats::default()
    };
    let mut claims = Vec::new();
    for pair in &run.pairs {
        match claim(catalog, run, pair) {
            Outcome::Claimed(found) => claims.extend(found),
            Outcome::Incomparable => stats.incomparable += 1,
            Outcome::OutsideCatalog => stats.outside_catalog += 1,
        }
    }
    stats.claims = claims.len();
    (claims, stats)
}

#[cfg(test)]
mod tests {
    use trakkin_mappings_source::projection::Shape;

    use super::*;
    use crate::{catalog::Catalog, testing::*};

    #[test]
    fn pairs_state_their_identity_and_every_unit_level_their_numbering_supports() {
        let catalog = Catalog::new(vec![
            item("a://film/1", Shape::Single, None),
            item("b://film/1", Shape::Single, None),
            item("a://show/1", Shape::Run, Some(12)),
            item("b://show/1", Shape::Run, Some(12)),
            ongoing("a://show/2", Some(3)),
            item("b://show/2", Shape::Run, Some(8)),
            item("a://show/3", Shape::Run, Some(52)),
            item("b://show/3", Shape::Run, Some(26)),
            item("c://series/1", Shape::Container, Some(40)),
            ongoing("a://show/4", None),
            ongoing("b://show/4", None),
        ]);
        let run = run(
            rule("pairs"),
            &[
                ("a://film/1", "b://film/1"),
                ("a://show/1", "b://show/1"),
                ("a://show/2", "b://show/2"),
                ("a://show/3", "b://show/3"),
                ("a://show/1", "c://series/1"),
                ("a://film/1", "b://show/1"),
                ("a://film/1", "z://missing/1"),
                ("a://show/4", "b://show/4"),
            ],
        );
        let (claims, stats) = claims(&catalog, &run);
        let episode = || "episode".parse().unwrap();
        assert_eq!(
            claims
                .iter()
                .map(|claim| (claim.a, claim.b, &claim.extent))
                .collect::<Vec<_>>(),
            [
                (0, 1, &Extent::Whole),
                (2, 3, &Extent::Whole),
                (
                    2,
                    3,
                    &Extent::Ordinal {
                        target: episode(),
                        end: Some(12)
                    }
                ),
                (4, 5, &Extent::Whole),
                (
                    4,
                    5,
                    &Extent::Ordinal {
                        target: episode(),
                        end: None
                    }
                ),
                (6, 7, &Extent::Whole),
                (2, 8, &Extent::Contained),
                (9, 10, &Extent::Whole),
            ]
        );
        assert!(
            claims[6]
                .text(&catalog)
                .ends_with("\"a://show/1\" => \"c://series/1\"\n")
        );
        assert_eq!(
            (
                stats.candidates,
                stats.claims,
                stats.incomparable,
                stats.outside_catalog
            ),
            (8, 8, 1, 1)
        );
    }

    #[test]
    fn print_runs_are_identified_and_mapped_on_each_countable_target() {
        use trakkin_mappings_source::projection::ItemTarget;
        let print = |root: &str, targets: &[(&str, Option<u64>)]| {
            let mut item = item(root, Shape::Run, None);
            item.media_class = "print".parse().unwrap();
            item.targets = targets
                .iter()
                .map(|(target, count)| {
                    (
                        target.parse().unwrap(),
                        ItemTarget {
                            count: *count,
                            comparable: true,
                            shape: Shape::Run,
                            complete: count.is_some(),
                        },
                    )
                })
                .collect();
            item
        };
        let catalog = Catalog::new(vec![
            print("a://book/1", &[("chapter", Some(40)), ("volume", None)]),
            print("b://book/1", &[("chapter", Some(40)), ("volume", Some(5))]),
            print("a://book/2", &[("chapter", Some(1)), ("volume", None)]),
            print("b://book/2", &[("chapter", None), ("volume", Some(1))]),
        ]);
        let run = run(
            rule("pairs"),
            &[("a://book/1", "b://book/1"), ("a://book/2", "b://book/2")],
        );
        let (claims, _) = claims(&catalog, &run);
        assert_eq!(
            claims
                .iter()
                .map(|claim| (claim.a, claim.b, &claim.extent))
                .collect::<Vec<_>>(),
            [
                (0, 1, &Extent::Whole),
                (
                    0,
                    1,
                    &Extent::Ordinal {
                        target: "chapter".parse().unwrap(),
                        end: Some(40)
                    }
                ),
                (2, 3, &Extent::Whole),
            ]
        );
    }
}
