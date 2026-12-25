use std::{cmp::Ordering, collections::BTreeMap, ops::Range};

use trakkin_mappings_source::projection::{Shape, TitleKind};

use crate::{
    catalog::{Catalog, Entry, Name, Slot, TitleKey},
    evidence::{Evidence, SECOND_NAME, TWO_IDENTIFIERS},
};

/// Entries that share a name are all compared while they are few. After that, only those that
/// came out at the same time are.
const NAMESAKES: usize = 64;
const SAME_TIME: i32 = 45;

/// Entries with this many days between them are different works, unless more than a name that
/// others have as well speaks for them.
const DIFFERENT_WORK: i32 = 800;
const POPULAR_NAME: usize = 5;

/// An ID that more entries than this share identifies nothing.
const SHARED_IDENTIFIER: usize = 12;

const PREFIXES: usize = 2;
const PREFIX_NAMESAKES: usize = 5;

/// Two entries of different services that may belong together. A run is always on the left of a
/// container.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Candidate {
    pub left: u32,
    pub right: u32,
    pub evidence: Evidence,
}

struct Names(Vec<(TitleKey, u32)>);

/// Finds the pairs that IDs or names suggest. Everything else about them is compared later.
pub(crate) fn candidates(catalog: &Catalog) -> Vec<Candidate> {
    let names = Names::new(catalog);
    let mut found = identified(catalog, &names);
    found.extend(namesakes(catalog, &names));
    found.extend(shortened(catalog, &names));
    merge(found)
}

pub(crate) fn merge(mut found: Vec<Candidate>) -> Vec<Candidate> {
    found.sort_unstable_by_key(|pair| (pair.left, pair.right));
    found.dedup_by(|next, kept| {
        let same = (next.left, next.right) == (kept.left, kept.right);
        if same {
            kept.evidence.identifier = kept.evidence.identifier.max(next.evidence.identifier);
            kept.evidence.name = kept.evidence.name.max(next.evidence.name);
            kept.evidence.relation = kept.evidence.relation.max(next.evidence.relation);
        }
        same
    });
    found
}

impl Candidate {
    /// Puts two entries in order, or rejects a pair that can't have anything in common.
    pub fn new(catalog: &Catalog, a: u32, b: u32, evidence: Evidence) -> Option<Self> {
        let (one, other) = (catalog.get(a), catalog.get(b));
        let comparable = match (one.shape, other.shape) {
            (Shape::Container, Shape::Single) | (Shape::Single, Shape::Container) => false,
            (Shape::Single, _) | (_, Shape::Single) => one.single() && other.single(),
            _ => true,
        };
        let shared = one.tags.iter().filter(|tag| other.tags.contains(tag));
        let shared = shared.map(|tag| catalog.telling(*tag)).max();
        let tags = match (one.tags.is_empty(), other.tags.is_empty(), shared) {
            (false, false, None) => return None,
            (true, true, _) | (.., Some(false)) => 0.0,
            (.., Some(true)) => 1.0,
            (.., None) => -1.0,
        };
        if one.source == other.source || one.class != other.class || !comparable {
            return None;
        }
        let swap = (one.container(), a) > (other.container(), b);
        let (left, right) = if swap { (b, a) } else { (a, b) };
        Some(Self {
            left,
            right,
            evidence: Evidence { tags, ..evidence },
        })
    }
}

impl Names {
    fn new(catalog: &Catalog) -> Self {
        let mut names = catalog
            .entries
            .iter()
            .enumerate()
            .flat_map(|(index, entry)| entry.names.iter().map(move |name| (name.key, index as u32)))
            .collect::<Vec<_>>();
        names.sort_unstable();
        names.dedup();
        Self(names)
    }

    fn of(&self, key: TitleKey) -> &[(TitleKey, u32)] {
        let start = self.0.partition_point(|(name, _)| *name < key);
        let end = start + self.0[start..].partition_point(|(name, _)| *name == key);
        &self.0[start..end]
    }
}

fn identified(catalog: &Catalog, names: &Names) -> Vec<Candidate> {
    let mut uses = Vec::new();
    for (index, entry) in catalog.entries.iter().enumerate() {
        for link in &entry.links {
            uses.push((*link, index as u32));
            uses.extend(catalog.find(*link).map(|other| (*link, other)));
        }
    }
    uses.sort_unstable();
    uses.dedup();
    let mut pairs = Vec::new();
    for entries in uses.chunk_by(|a, b| a.0 == b.0) {
        if entries.len() > SHARED_IDENTIFIER {
            continue;
        }
        let neutral = catalog.find(entries[0].0).is_none();
        for (at, (_, a)) in entries.iter().enumerate() {
            for (_, b) in &entries[at + 1..] {
                let evidence = Evidence {
                    identifier: Evidence::one_identifier(neutral),
                    name: shared_name(names, catalog.get(*a), catalog.get(*b)),
                    ..Evidence::default()
                };
                pairs.extend(Candidate::new(catalog, *a, *b, evidence));
            }
        }
    }
    pairs.sort_unstable_by_key(|pair| (pair.left, pair.right));
    pairs
        .chunk_by(|a, b| (a.left, a.right) == (b.left, b.right))
        .map(|same| {
            let mut pair = same[0];
            if same.len() > 1 {
                pair.evidence.identifier = TWO_IDENTIFIERS;
            }
            pair
        })
        .collect()
}

fn namesakes(catalog: &Catalog, names: &Names) -> Vec<Candidate> {
    let mut pairs = Vec::new();
    for entries in names.0.chunk_by(|a, b| a.0 == b.0) {
        let mut slots = BTreeMap::<(u8, Slot), Vec<u32>>::new();
        for (_, index) in entries {
            let entry = catalog.get(*index);
            slots
                .entry((entry.class, entry.slot()))
                .or_default()
                .push(*index);
        }
        let key = entries[0].0;
        let slots = slots.values().collect::<Vec<_>>();
        for (at, some) in slots.iter().enumerate() {
            for others in &slots[at + 1..] {
                let few = some.len() * others.len() <= NAMESAKES;
                let mut others = (*others).clone();
                others.sort_by_key(|index| catalog.get(*index).first);
                for a in *some {
                    let range = if few {
                        0..others.len()
                    } else {
                        same_time(catalog, *a, &others)
                    };
                    for b in &others[range] {
                        let (one, other) = (catalog.get(*a), catalog.get(*b));
                        if one.single() && other.single() && apart(one, other) > DIFFERENT_WORK {
                            continue;
                        }
                        let (name, theirs) = (named(one, key), named(other, key));
                        let evidence = Evidence {
                            name: Evidence::same_name(name, theirs) - Evidence::chance(name, few),
                            ..Evidence::default()
                        };
                        pairs.extend(Candidate::new(catalog, *a, *b, evidence));
                    }
                }
            }
        }
    }
    pairs.sort_unstable_by(|a, b| {
        let by_name = b.evidence.name.total_cmp(&a.evidence.name);
        (a.left, a.right).cmp(&(b.left, b.right)).then(by_name)
    });
    pairs
        .chunk_by(|a, b| (a.left, a.right) == (b.left, b.right))
        .map(|same| {
            let mut pair = same[0];
            if same.len() > 1 {
                pair.evidence.name += SECOND_NAME;
            }
            pair
        })
        .collect()
}

/// A season can carry the name of its show and more, so its first words are looked up as well.
fn shortened(catalog: &Catalog, names: &Names) -> Vec<Candidate> {
    let mut pairs = Vec::new();
    for (index, entry) in catalog.entries.iter().enumerate() {
        let mut found = BTreeMap::<Slot, Vec<(usize, u32)>>::new();
        let prefixes = entry.names.iter().flat_map(|name| &name.prefixes);
        for (key, letters) in prefixes {
            let mut containers = BTreeMap::<Slot, Vec<u32>>::new();
            for (_, other) in names.of(*key) {
                let container = catalog.get(*other);
                if container.container() && container.tags.iter().any(|t| entry.tags.contains(t)) {
                    containers.entry(container.slot()).or_default().push(*other);
                }
            }
            for (slot, others) in containers {
                if others.len() <= PREFIX_NAMESAKES {
                    let found = found.entry(slot).or_default();
                    found.extend(others.into_iter().map(|other| (*letters, other)));
                }
            }
        }
        for mut others in found.into_values() {
            others.sort_unstable_by(|a, b| b.cmp(a));
            let shortest = others
                .chunk_by(|a, b| a.0 == b.0)
                .take(PREFIXES)
                .last()
                .map_or(0, |last| last[0].0);
            for (letters, other) in others.iter().filter(|other| other.0 >= shortest) {
                let evidence = Evidence {
                    name: Evidence::part_of_name(*letters),
                    ..Evidence::default()
                };
                pairs.extend(Candidate::new(catalog, index as u32, *other, evidence));
            }
        }
    }
    pairs
}

fn shared_name(names: &Names, one: &Entry, other: &Entry) -> f32 {
    let telling = |key| apart(one, other) <= DIFFERENT_WORK || names.of(key).len() < POPULAR_NAME;
    one.names
        .iter()
        .flat_map(|name| other.names.iter().map(move |theirs| (name, theirs)))
        .filter(|(name, theirs)| name.key == theirs.key && telling(name.key))
        .map(|(name, theirs)| Evidence::same_name(name, theirs))
        .fold(0.0, f32::max)
}

fn named(entry: &Entry, key: TitleKey) -> &Name {
    let names = || entry.names.iter().filter(|name| name.key == key);
    names()
        .find(|name| name.kind == TitleKind::Native)
        .or_else(|| names().next())
        .expect("the entry has this name")
}

fn apart(a: &Entry, b: &Entry) -> i32 {
    match (a.first, b.first) {
        (Some(a), Some(b)) => (a - b).abs(),
        _ => 0,
    }
}

fn same_time(catalog: &Catalog, index: u32, others: &[u32]) -> Range<usize> {
    let Some(first) = catalog.get(index).first else {
        return 0..0;
    };
    let before = |limit: i32| {
        others
            .partition_point(|other| catalog.get(*other).first.cmp(&Some(limit)) == Ordering::Less)
    };
    before(first - SAME_TIME)..before(first + SAME_TIME + 1)
}
