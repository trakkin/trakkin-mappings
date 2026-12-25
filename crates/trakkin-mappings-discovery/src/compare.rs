use std::{
    collections::HashMap,
    num::NonZeroUsize,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

use crate::{
    candidates::{Candidate, merge},
    catalog::{Catalog, Slot},
    evidence::{Evidence, LEAD, WORTH_ASKING},
    lists::Lists,
    nodes::{Claim, Node, Nodes},
    place::{Link, place},
};

/// How far a franchise is followed from one entry to the next.
const ROUNDS: usize = 4;

/// Units found by this much more than the next best place are where they were found.
const CLEAR: f32 = 2.0;

/// With this much from titles, two entries are the same even if a third one is as well.
const CERTAIN: f32 = 6.0;

const CHUNK: usize = 64;

/// What comparing two entries found.
pub(crate) struct Comparison {
    pub left: u32,
    pub right: u32,
    pub evidence: Evidence,
    pub lists: Vec<Placed>,
}

/// Where the units of one list are in the list of the same target on the other side.
pub(crate) struct Placed {
    pub left: usize,
    pub right: usize,
    pub links: Vec<Link>,
}

/// Compares every candidate. A run that belongs to a container suggests the same container for
/// the runs it is related to, so those are compared next.
pub(crate) fn compare(
    catalog: &Catalog,
    lists: &Lists,
    mut candidates: Vec<Candidate>,
    threads: NonZeroUsize,
) -> Vec<Comparison> {
    let mut comparisons = Vec::<Comparison>::new();
    let mut known = HashMap::<(u32, u32), usize>::new();
    for _ in 0..ROUNDS {
        candidates.retain(|pair| match known.get(&(pair.left, pair.right)) {
            Some(&index) => {
                let relation = &mut comparisons[index].evidence.relation;
                *relation = relation.max(pair.evidence.relation);
                false
            }
            None => true,
        });
        let found = in_parallel(threads, &candidates, |pair| pair.compare(catalog, lists));
        for comparison in found {
            // Only these can be suggested again.
            if part(catalog, comparison.left, comparison.right) {
                known.insert((comparison.left, comparison.right), comparisons.len());
            } else if !comparison.likely() {
                continue;
            }
            comparisons.push(comparison);
        }
        candidates = merge(related(catalog, &comparisons));
    }
    comparisons.retain(Comparison::likely);
    comparisons
}

impl Comparison {
    pub fn entries(&self) -> [u32; 2] {
        [self.left, self.right]
    }

    pub fn likely(&self) -> bool {
        self.evidence.total() >= WORTH_ASKING
    }

    /// Whether the two are the same work rather than parts of one another. A container can list
    /// more seasons than another, but a longer run is a different one unless an ID says otherwise.
    fn covers(&self, catalog: &Catalog, lists: &Lists) -> bool {
        let containers = catalog.get(self.left).container();
        self.evidence.identifier > 0.0
            || self.lists.iter().all(|placed| {
                let ours = &lists.of(self.left)[placed.left];
                let theirs = &lists.of(self.right)[placed.right];
                let (a, b) = (ours.regular(), theirs.regular());
                let units = if containers { a.min(b) } else { a.max(b) };
                ours.open || theirs.open || placed.links.len() * 5 >= units * 4
            })
    }

    /// The entries and units that are the same if the comparison is right.
    pub fn same(&self, nodes: &Nodes) -> Vec<[Node; 2]> {
        let [left, right] = [self.left, self.right].map(|entry| nodes.catalog.get(entry));
        let alike = left.container() == right.container()
            && left.single() == right.single()
            && self.covers(nodes.catalog, nodes.lists);
        let units = self.lists.iter().flat_map(|placed| {
            let clear = placed.links.iter().filter(|link| link.lead >= CLEAR);
            clear.map(|link| {
                [
                    nodes.unit(self.left, placed.left, link.left),
                    nodes.unit(self.right, placed.right, link.right),
                ]
            })
        });
        let entries = alike.then_some([self.left, self.right]);
        entries.into_iter().chain(units).collect()
    }

    pub fn accepted(&self, catalog: &Catalog) -> bool {
        self.evidence.enough(catalog.get(self.left).single())
    }
}

impl Candidate {
    fn compare(&self, catalog: &Catalog, lists: &Lists) -> Comparison {
        let (left, right) = (catalog.get(self.left), catalog.get(self.right));
        let mut evidence = self.evidence;
        let mut placed = Vec::new();
        let part = part(catalog, self.left, self.right);
        if left.differs(right) {
            evidence.different_identifiers();
        }
        if !part {
            evidence.first_dates(left, right);
            evidence.different_names();
        }
        if !left.single() || !right.single() {
            let mut placements = Vec::new();
            for (a, ours) in lists.of(self.left).iter().enumerate() {
                for (b, theirs) in lists.of(self.right).iter().enumerate() {
                    if ours.target != theirs.target
                        || ours.units.is_empty()
                        || theirs.units.is_empty()
                    {
                        continue;
                    }
                    let mut placement = place(ours, theirs, part, &lists.common);
                    if !part {
                        placement.fit = Evidence::sizes(ours, theirs, placement.links.len());
                    }
                    placed.push(Placed {
                        left: a,
                        right: b,
                        links: placement.links.clone(),
                    });
                    placements.push(placement);
                }
            }
            let best = placements
                .iter()
                .max_by_key(|placement| placement.links.len());
            if let Some(best) = best {
                evidence.units(best);
            }
        }
        Comparison {
            left: self.left,
            right: self.right,
            evidence,
            lists: placed,
        }
    }
}

/// Whether the left entry can only be a part of the right one.
fn part(catalog: &Catalog, left: u32, right: u32) -> bool {
    !catalog.get(left).container() && catalog.get(right).container()
}

/// Suggests the container that each run surely belongs to for every run related to it.
fn related(catalog: &Catalog, comparisons: &[Comparison]) -> Vec<Candidate> {
    let mut homes = HashMap::<(u32, Slot), (f32, f32, &Comparison)>::new();
    for comparison in comparisons {
        if !part(catalog, comparison.left, comparison.right) || !comparison.accepted(catalog) {
            continue;
        }
        let total = comparison.evidence.total();
        homes
            .entry((comparison.left, catalog.get(comparison.right).slot()))
            .and_modify(|(best, second, home)| {
                if total > *best {
                    (*best, *second, *home) = (total, *best, comparison);
                } else {
                    *second = second.max(total);
                }
            })
            .or_insert((total, f32::MIN, comparison));
    }
    let mut found = Vec::new();
    for ((run, _), (best, second, home)) in &homes {
        if best - second < LEAD {
            continue;
        }
        for (kind, reference) in &catalog.get(*run).relations {
            let Some(other) = catalog.find(*reference) else {
                continue;
            };
            let evidence = Evidence {
                relation: Evidence::related(*kind),
                ..Evidence::default()
            };
            found.extend(Candidate::new(catalog, other, home.right, evidence));
        }
    }
    found
}

/// Runs the work on several threads and returns the results in order.
pub(crate) fn in_parallel<T: Sync, R: Send>(
    threads: NonZeroUsize,
    items: &[T],
    work: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    let chunks = items.chunks(CHUNK).collect::<Vec<_>>();
    let next = AtomicUsize::new(0);
    let mut results = thread::scope(|scope| {
        let workers = (0..threads.get())
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    while let Some(chunk) = {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        chunks.get(index).map(|chunk| (index, *chunk))
                    } {
                        done.push((chunk.0, chunk.1.iter().map(&work).collect::<Vec<_>>()));
                    }
                    done
                })
            })
            .collect::<Vec<_>>();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("a worker failed"))
            .collect::<Vec<_>>()
    });
    results.sort_unstable_by_key(|(index, _)| *index);
    results
        .into_iter()
        .flat_map(|(_, results)| results)
        .collect()
}

/// Turns the comparisons into claims about entries and units.
pub(crate) fn claims(nodes: &Nodes, comparisons: &[Comparison]) -> Vec<Claim> {
    let claims = (0..).zip(comparisons).flat_map(|(pair, found)| {
        let strength = found.evidence.total();
        let accepted = found.accepted(nodes.catalog);
        let certain = found.evidence.titles >= CERTAIN;
        let same = found.same(nodes).into_iter();
        same.map(move |nodes| Claim {
            nodes,
            pair,
            strength,
            accepted,
            certain,
        })
    });
    claims.collect()
}
