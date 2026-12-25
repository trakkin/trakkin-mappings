use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use num_rational::BigRational;
use num_traits::ToPrimitive;
use trakkin_mappings_corpus::Snapshot;
use trakkin_mappings_language::{
    Alignment, Comparison, Digest, Domain, Fragment, Interval, Meaning, NativeRef, Polarity,
    Record, compare_meanings, evaluate, resolve,
};

use crate::{
    anchors::Anchors,
    candidates::Candidate,
    catalog::{Catalog, Slot, fingerprint},
    evidence::Evidence,
    nodes::{Node, Nodes},
    statement::owned,
};

/// How much work checking one statement against the contributions around it may take.
const RESOLUTION_LIMIT: usize = 200_000;

/// What people decided. Everything that is found has to fit around it.
#[derive(Default)]
pub(crate) struct Contributions {
    meanings: Vec<Meaning>,
    /// The meanings that each entry is part of.
    entries: BTreeMap<NativeRef, BTreeSet<usize>>,
    /// The contributions that are written anew because their units moved.
    pub followed: BTreeMap<Digest, Record>,
}

/// What the contributions say about single entries and units.
#[derive(Default)]
pub(crate) struct Decisions {
    pub same: Vec<[Node; 2]>,
    /// The smaller one comes first.
    different: HashSet<[Node; 2]>,
    /// All that a node is on another service, which can be nothing.
    settled: HashMap<(Node, Slot), Vec<Node>>,
    stated: HashSet<[Address; 2]>,
}

/// A place in one order of one list of an entry.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Address {
    pub entry: u32,
    pub list: usize,
    pub order: usize,
    pub place: usize,
}

#[derive(Clone, Copy)]
struct Numbered {
    number: i64,
    node: Node,
    address: Option<Address>,
}

impl Contributions {
    pub fn new(snapshot: &Snapshot, anchors: &Anchors) -> Self {
        let mut contributions = Self::default();
        for (id, assertion) in snapshot.assertions(None, usize::MAX) {
            if owned(&assertion.record) {
                continue;
            }
            let followed = anchors.follow(&assertion.record).filter(|record| {
                let new = record.assertion_id();
                let mut others = contributions.followed.values();
                let taken = |other: &Record| !owned(other);
                new == *id
                    || (snapshot.get(&new).is_none_or(|other| !taken(&other.record))
                        && others.all(|other| other.assertion_id() != new))
            });
            let meaning = followed
                .as_ref()
                .and_then(|record| evaluate(record, &mut Default::default()).ok())
                .unwrap_or_else(|| assertion.evaluated());
            for root in roots(&meaning) {
                let meanings = contributions.entries.entry(root.clone()).or_default();
                meanings.insert(contributions.meanings.len());
            }
            contributions.meanings.push(meaning);
            contributions
                .followed
                .extend(followed.map(|record| (id.clone(), record)));
        }
        contributions
    }

    /// Every two entries that people mapped to each other.
    pub fn candidates(&self, catalog: &Catalog) -> Vec<Candidate> {
        let mapped = self.meanings.iter();
        mapped
            .filter(|meaning| meaning.operator.polarity == Polarity::Assert)
            .flat_map(|meaning| {
                let entries = |side: &[Interval]| {
                    side.iter()
                        .filter_map(|interval| find(catalog, interval.domain.root()))
                        .collect::<BTreeSet<_>>()
                };
                let (left, right) = (entries(&meaning.left), entries(&meaning.right));
                left.into_iter()
                    .flat_map(move |one| right.clone().into_iter().map(move |other| (one, other)))
            })
            .filter_map(|(one, other)| Candidate::new(catalog, one, other, Evidence::contributed()))
            .collect()
    }

    /// Works out which entries and units people meant.
    pub fn decisions(&self, nodes: &Nodes) -> Decisions {
        let mut decisions = Decisions::default();
        for meaning in &self.meanings {
            let same = meaning.operator.polarity == Polarity::Assert;
            if same {
                decisions.settle(nodes, &meaning.left, &meaning.right);
                decisions.settle(nodes, &meaning.right, &meaning.left);
            }
            let Alignment::Positional(fragments) = &meaning.alignment else {
                continue;
            };
            if !meaning.exact() {
                continue;
            }
            for [one, other] in fragments.iter().flat_map(|fragment| pairs(nodes, fragment)) {
                if same {
                    decisions.map(nodes, one, other);
                } else {
                    let [a, b] = [one.node, other.node];
                    decisions.different.insert([a.min(b), a.max(b)]);
                }
            }
        }
        decisions
    }

    /// Whether a statement says something new that no contribution speaks against.
    pub fn allow(&self, record: &Record) -> bool {
        let selections = record.statement().selections();
        let mut roots = selections.map(|selection| &selection.root);
        if !roots.any(|root| self.entries.contains_key(root)) {
            return true;
        }
        evaluate(record, &mut Default::default()).is_ok_and(|meaning| self.fits(meaning))
    }

    /// Follows the contributions around a statement and checks that all of them can be true
    /// together.
    fn fits(&self, candidate: Meaning) -> bool {
        let mut pending = roots(&candidate).collect::<BTreeSet<_>>();
        let mut visited = BTreeSet::new();
        let mut around = BTreeSet::new();
        while let Some(root) = pending.pop_first() {
            visited.insert(root);
            for &index in self.entries.get(root).into_iter().flatten() {
                if around.insert(index) {
                    let others = roots(&self.meanings[index]);
                    pending.extend(others.filter(|root| !visited.contains(root)));
                }
            }
        }
        let around = || around.iter().map(|&index| &self.meanings[index]);
        let repeated = around().any(|existing| {
            existing.operator.polarity == Polarity::Assert
                && matches!(
                    compare_meanings(&candidate, existing),
                    Comparison::DuplicateMeaning
                        | Comparison::IncompatibleAlignment
                        | Comparison::OverlappingCoverage
                )
        });
        let all = around().map(|meaning| (0, meaning.clone()));
        !repeated
            && resolve(all.chain([(1, candidate.clone())]), RESOLUTION_LIMIT)
                .is_ok_and(|all| all.effective.last().and_then(Option::as_ref) == Some(&candidate))
    }
}

impl Decisions {
    /// Whether two nodes can't be the same, because people said so or mapped them to others.
    pub fn apart(&self, nodes: &Nodes, one: Node, other: Node) -> bool {
        let elsewhere = |a: Node, b: Node| {
            let known = self.settled.get(&(a, nodes.slot(b)));
            known.is_some_and(|known| {
                let mut known = known.iter();
                known.all(|&node| node != b && nodes.entry(node) != b)
            })
        };
        [[one, other], [nodes.entry(one), nodes.entry(other)]]
            .into_iter()
            .any(|[a, b]| {
                self.different.contains(&[a.min(b), a.max(b)]) || elsewhere(a, b) || elsewhere(b, a)
            })
    }

    /// Whether a contribution already maps two places to each other.
    pub fn states(&self, one: Address, other: Address) -> bool {
        self.stated.contains(&[one, other])
    }

    /// Notes that people decided what these units are on another service.
    fn settle(&mut self, nodes: &Nodes, units: &[Interval], others: &[Interval]) {
        for unit in units.iter().flat_map(|interval| numbered(nodes, interval)) {
            let entries = others.iter().map(|interval| interval.domain.root());
            for other in entries.filter_map(|root| find(nodes.catalog, root)) {
                let slot = nodes.slot(other);
                self.settled.entry((unit.node, slot)).or_default();
            }
        }
    }

    fn map(&mut self, nodes: &Nodes, one: Numbered, other: Numbered) {
        self.same.push([one.node, other.node]);
        for [a, b] in [[one, other], [other, one]] {
            let known = self.settled.entry((a.node, nodes.slot(b.node)));
            known.or_default().push(b.node);
            let addresses = a.address.zip(b.address);
            self.stated.extend(addresses.map(|(a, b)| [a, b]));
        }
    }
}

fn roots(meaning: &Meaning) -> impl Iterator<Item = &NativeRef> {
    let intervals = meaning.left.iter().chain(&meaning.right);
    intervals.map(|interval| interval.domain.root())
}

fn find(catalog: &Catalog, root: &NativeRef) -> Option<u32> {
    catalog.find(fingerprint(root.as_str()))
}

fn pairs(nodes: &Nodes, fragment: &Fragment) -> Vec<[Numbered; 2]> {
    let start = |interval: &Interval| interval.lower.to_integer().to_i64();
    let (Some(left), Some(right)) = (start(&fragment.origin), start(&fragment.target)) else {
        return Vec::new();
    };
    let others = numbered(nodes, &fragment.target);
    let others = others
        .into_iter()
        .map(|other| (other.number, other))
        .collect::<HashMap<_, _>>();
    numbered(nodes, &fragment.origin)
        .into_iter()
        .filter_map(|one| Some([one, *others.get(&(one.number - left + right))?]))
        .collect()
}

/// Everything in an interval by its number. An entry as a whole is number zero of its own.
fn numbered(nodes: &Nodes, interval: &Interval) -> Vec<Numbered> {
    let Some(entry) = find(nodes.catalog, interval.domain.root()) else {
        return Vec::new();
    };
    let Domain::Axis { target, at, .. } = &interval.domain else {
        let whole = matches!(interval.domain, Domain::Id(_)).then_some(Numbered {
            number: 0,
            node: entry,
            address: None,
        });
        return whole.into_iter().collect();
    };
    let inside = |number: i64| {
        let number = BigRational::from_integer(number.into());
        number >= interval.lower && interval.upper.as_ref().is_none_or(|upper| number < *upper)
    };
    let mut found = Vec::new();
    for (list, listed) in nodes.lists.of(entry).iter().enumerate() {
        let orders = listed.orders.iter().enumerate();
        for (order, listed) in orders.filter(|_| listed.target == *target) {
            let segment = listed.segments.iter().find(|segment| segment.at == *at);
            for place in segment.map_or(0..0, |segment| segment.places.clone()) {
                let listed = listed.places[place];
                if inside(listed.number) {
                    found.push(Numbered {
                        number: listed.number,
                        node: nodes.unit(entry, list, listed.unit),
                        address: Some(Address {
                            entry,
                            list,
                            order,
                            place,
                        }),
                    });
                }
            }
        }
    }
    found
}
