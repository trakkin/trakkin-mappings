use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use num_rational::BigRational;
use num_traits::Zero;
use trakkin_mappings_corpus::Snapshot;
use trakkin_mappings_language::{
    Alignment, Digest, Domain, Fragment, Interval, Meaning, NativeRef, Polarity,
    compare_upper_bounds, evaluate, parse_record,
};

use crate::{patch::Proof, rules::Tier, select::Discovered};

const MAX_ROOTS: usize = 256;
const MAX_ASSERTIONS: usize = 1024;
const MAX_STEPS: usize = 200_000;

pub(crate) type Additions<'a> = BTreeMap<&'a NativeRef, Vec<&'a Discovered>>;

#[derive(Default)]
struct Translations(BTreeMap<Domain, Vec<Fragment>>);

pub(crate) fn endpoints(mapping: &Discovered) -> impl Iterator<Item = &NativeRef> {
    [&mapping.left, &mapping.right]
        .into_iter()
        .chain(&mapping.endpoints)
}

pub(crate) fn additions<'a>(items: impl Iterator<Item = &'a Discovered>) -> Additions<'a> {
    let mut index = Additions::new();
    for mapping in items {
        for root in endpoints(mapping) {
            index.entry(root).or_default().push(mapping);
        }
    }
    index
}

pub(crate) fn component<'a>(
    snapshot: &'a Snapshot,
    additions: &Additions<'a>,
    roots: impl Iterator<Item = &'a NativeRef>,
    mut visit: impl FnMut(&'a Digest, Option<&'a Discovered>),
) -> Option<BTreeSet<NativeRef>> {
    let mut pending = roots.cloned().collect::<Vec<_>>();
    let mut visited = BTreeSet::new();
    let mut records = BTreeSet::new();
    while let Some(root) = pending.pop() {
        if !visited.insert(root.clone()) {
            continue;
        }
        if visited.len() > MAX_ROOTS {
            return None;
        }
        for (id, row) in snapshot.by_reference(&root, None, MAX_ASSERTIONS + 1) {
            if records.insert(id) {
                visit(id, None);
                pending.extend(row.record.statement().selections().map(|s| s.root.clone()));
            }
            if records.len() > MAX_ASSERTIONS {
                return None;
            }
        }
        for other in additions.get(&root).into_iter().flatten() {
            if records.insert(&other.id) {
                visit(&other.id, Some(other));
                pending.extend(endpoints(other).cloned());
            }
            if records.len() > MAX_ASSERTIONS {
                return None;
            }
        }
    }
    Some(visited)
}

pub(crate) fn guard(
    snapshot: &Snapshot,
    mappings: &[Discovered],
    groups: &mut BTreeMap<usize, Proof>,
) -> Result<()> {
    let incoming = additions(mappings.iter().filter(|m| {
        m.tier == Tier::Commit && groups[&m.group] == Proof::Live && !snapshot.contains(&m.id)
    }));
    let mut checked = BTreeSet::new();
    for mapping in incoming.values().flatten() {
        if !checked.insert(&mapping.id) {
            continue;
        }
        let mut members = Vec::new();
        let mut existing = Vec::new();
        let roots = component(snapshot, &incoming, endpoints(mapping), |id, new| {
            if let Some(member) = new {
                checked.insert(id);
                members.push(member);
            } else {
                existing.push(id);
            }
        });
        let proof = if roots.is_none() {
            Proof::Limit
        } else {
            let mut graph = Translations::default();
            for id in existing {
                graph.add(snapshot.get(id).expect("indexed assertion").evaluated());
            }
            for member in &members {
                let record = parse_record(&member.text, Default::default())?;
                graph.add(evaluate(&record, &mut Default::default())?);
            }
            graph.check()
        };
        if proof != Proof::Live {
            groups.insert(mapping.group, proof);
            for member in members {
                groups.insert(member.group, proof);
            }
        }
    }
    Ok(())
}

impl Translations {
    fn add(&mut self, meaning: Meaning) {
        if meaning.operator.polarity != Polarity::Assert || !meaning.exact() {
            return;
        }
        if let Alignment::Positional(parts) = meaning.alignment {
            for part in parts {
                self.0
                    .entry(part.target.domain.clone())
                    .or_default()
                    .push(part.reversed());
                self.0
                    .entry(part.origin.domain.clone())
                    .or_default()
                    .push(part);
            }
        }
    }

    fn check(&self) -> Proof {
        let mut budget = MAX_STEPS;
        for (start, edges) in &self.0 {
            if edges.len() < 2 || !matches!(start, Domain::Axis { .. }) {
                continue;
            }
            // All windows stay in the start domain; traversing an edge changes only the offset.
            let mut pending = edges
                .iter()
                .map(|edge| (edge.origin.clone(), BigRational::zero()))
                .collect::<Vec<_>>();
            let mut seen = BTreeMap::<&Domain, Vec<(Interval, BigRational)>>::new();
            while let Some((window, offset)) = pending.pop() {
                let (domain, next) = self
                    .0
                    .get_key_value(&window.domain)
                    .expect("reversible edge");
                if domain == start && !offset.is_zero() {
                    return Proof::Inconsistent;
                }
                let prior = seen.entry(domain).or_default();
                let Some(left) = budget.checked_sub(1 + prior.len() + next.len()) else {
                    return Proof::Limit;
                };
                budget = left;
                if prior
                    .iter()
                    .any(|(range, shift)| shift == &offset && range.contains(&window))
                {
                    continue;
                }
                for edge in next {
                    let lower = window.lower.clone().max(&edge.origin.lower - &offset);
                    let bound = edge.origin.upper.as_ref().map(|end| end - &offset);
                    let upper =
                        if compare_upper_bounds(window.upper.as_ref(), bound.as_ref()).is_lt() {
                            window.upper.clone()
                        } else {
                            bound
                        };
                    if upper.as_ref().is_some_and(|end| lower >= *end) {
                        continue;
                    }
                    let shift = &offset + &edge.target.lower - &edge.origin.lower;
                    pending.push((
                        Interval {
                            domain: edge.target.domain.clone(),
                            lower,
                            upper,
                        },
                        shift,
                    ));
                }
                prior.push((window, offset));
            }
        }
        Proof::Live
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(records: &[&str]) -> Proof {
        let mut graph = Translations::default();
        for text in records {
            let record = parse_record(text, Default::default()).unwrap();
            graph.add(evaluate(&record, &mut Default::default()).unwrap());
        }
        graph.check()
    }

    #[test]
    fn inconsistent_closed_walk_requires_overlapping_windows() {
        let a = "a://x :: part(part=1..10) <=> b://x :: part(part=5..14)";
        let b = "b://x :: part(part=6..) <=> c://x :: part(part=1..)";
        let good = "a://x :: part(part=2..) <=> c://x :: part(part=1..)";
        let bad = "a://x :: part(part=10) <=> c://x :: part(part=10)";
        let separate = "a://x :: part(part=20) <=> c://x :: part(part=20)";
        assert_eq!(check(&[a, b, good]), Proof::Live);
        assert_eq!(check(&[a, b, bad]), Proof::Inconsistent);
        assert_eq!(check(&[a, b, separate]), Proof::Live);
    }

    #[test]
    fn conflicting_positions_can_be_linked_through_native_ids() {
        let a = "a://x :: part(part=1) <=> b://y";
        let b = "b://y <=> c://z";
        let c = "a://x :: part(part=2) <=> c://z";
        assert_eq!(check(&[a, b, c]), Proof::Inconsistent);
        assert_eq!(check(&[a, "b://y => c://z", c]), Proof::Live);
    }
}
