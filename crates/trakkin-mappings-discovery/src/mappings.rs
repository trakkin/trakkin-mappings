use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::Range,
};

use trakkin_mappings_language::NativeRef;

use crate::{
    catalog::Entry,
    contributions::Address,
    lists::{List, Order, Segment},
    nodes::{Clusters, Node},
    statement::{numbers, quote, selection},
};

/// Two segments are the same when at least four in five units of each are in the other.
const SAME: usize = 4;
const OF: usize = 5;

/// What two entries have in common.
pub(crate) struct Mappings {
    pub entries: [u32; 2],
    /// The sources of the other entries that also have it.
    pub others: BTreeSet<u8>,
    pub statements: BTreeSet<String>,
}

struct Writer<'a> {
    clusters: &'a Clusters<'a>,
    entries: [u32; 2],
    orders: usize,
    /// Both entries are the same work.
    whole: bool,
    /// The units that are the same, each with the list it is in.
    units: BTreeSet<[(usize, u32); 2]>,
    statements: BTreeSet<String>,
}

/// One order of one list of an entry.
#[derive(Clone, Copy)]
struct View<'a> {
    entry: u32,
    root: &'a NativeRef,
    index: usize,
    list: &'a List,
    rank: usize,
    order: &'a Order,
}

/// Places that follow each other on both sides.
struct Stretch {
    left: Range<usize>,
    right: Range<usize>,
}

/// How many places two segments share.
type Shared = BTreeMap<[usize; 2], usize>;

/// Writes every two entries that share something, in all the orders of both. Only entries of
/// published sources get mappings.
pub(crate) fn mappings(clusters: &Clusters, published: &[bool]) -> Vec<Mappings> {
    let nodes = clusters.nodes;
    let source = |entry: u32| nodes.catalog.get(entry).source;
    let mut shared = Vec::<([u32; 2], [Node; 2])>::new();
    for cluster in clusters.iter() {
        let mut public = cluster
            .into_iter()
            .map(|node| (nodes.entry(node), node))
            .filter(|(entry, _)| published[usize::from(source(*entry))])
            .collect::<Vec<_>>();
        public.sort_unstable();
        for (at, one) in public.iter().enumerate() {
            for other in &public[at + 1..] {
                if source(one.0) != source(other.0) {
                    shared.push(([one.0, other.0], [one.1, other.1]));
                }
            }
        }
    }
    shared.sort_unstable();
    shared
        .chunk_by(|a, b| a.0 == b.0)
        .map(|shared| {
            let entries = shared[0].0;
            let own = entries.map(source);
            let everywhere = shared.iter().flat_map(|(_, [node, _])| clusters.of(*node));
            let same = shared.iter().map(|(_, pair)| *pair);
            Mappings {
                entries,
                others: everywhere
                    .map(|node| source(nodes.entry(node)))
                    .filter(|source| !own.contains(source))
                    .collect(),
                statements: write(clusters, entries, same, usize::MAX),
            }
        })
        .collect()
}

/// Writes what two entries share if these nodes are the same, in so many orders of each.
pub(crate) fn write(
    clusters: &Clusters,
    entries: [u32; 2],
    shared: impl Iterator<Item = [Node; 2]>,
    orders: usize,
) -> BTreeSet<String> {
    let mut writer = Writer {
        clusters,
        entries,
        orders,
        whole: false,
        units: BTreeSet::new(),
        statements: BTreeSet::new(),
    };
    for pair in shared {
        writer.share(pair);
    }
    writer.write();
    writer.statements
}

impl<'a> Writer<'a> {
    fn entry(&self, side: usize) -> &'a Entry {
        self.clusters.nodes.catalog.get(self.entries[side])
    }

    fn lists(&self, side: usize) -> &'a [List] {
        self.clusters.nodes.lists.of(self.entries[side])
    }

    fn views(&self, side: usize) -> Vec<View<'a>> {
        let (entry, root) = (self.entries[side], &self.entry(side).reference);
        let lists = self.lists(side).iter().enumerate();
        lists
            .flat_map(|(index, list)| {
                let orders = list.orders.iter().enumerate().take(self.orders);
                orders.map(move |(rank, order)| View {
                    entry,
                    root,
                    index,
                    list,
                    rank,
                    order,
                })
            })
            .collect()
    }

    fn share(&mut self, pair: [Node; 2]) {
        let owned = pair.map(|node| self.clusters.nodes.owner(node).1);
        self.whole |= owned == [None, None];
        for (a, ours) in self.lists(0).iter().enumerate() {
            for (b, theirs) in self.lists(1).iter().enumerate() {
                let unit = |side: usize, list: usize| match owned[side] {
                    Some((of, unit)) => (of == list).then_some(unit),
                    None => self.entry(side).single().then_some(0),
                };
                if ours.target == theirs.target
                    && let (Some(one), Some(other)) = (unit(0, a), unit(1, b))
                {
                    self.units.insert([(a, one), (b, other)]);
                }
            }
        }
        // A work of one unit is the same as that unit, in every place it has.
        for (side, unit) in [(0, owned[1]), (1, owned[0])] {
            if owned[side].is_some() || !self.entry(side).single() {
                continue;
            }
            let Some((list, unit)) = unit else { continue };
            let whole = quote(&self.entry(side).reference);
            for view in self
                .views(1 - side)
                .iter()
                .filter(|view| view.index == list)
            {
                let places = view.order.places.iter().enumerate();
                self.statements.extend(
                    places
                        .filter(|(_, place)| place.unit == unit)
                        .map(|(at, _)| format!("{whole} <=> {}", view.range(&(at..at + 1), false))),
                );
            }
        }
    }

    fn write(&mut self) {
        if self.whole {
            let [left, right] = [0, 1].map(|side| quote(&self.entry(side).reference));
            self.statements.insert(format!("{left} <=> {right}"));
        }
        for left in self.views(0) {
            for right in self.views(1) {
                if left.list.target == right.list.target {
                    let shared = self.stretches(left, right);
                    self.segments(left, right, &shared);
                }
            }
        }
    }

    /// For every unit on the left, its places on the right.
    fn places(&self, left: View, right: View) -> HashMap<u32, Vec<usize>> {
        let mut listed = HashMap::<_, Vec<_>>::new();
        for (at, place) in right.order.places.iter().enumerate() {
            listed.entry(place.unit).or_default().push(at);
        }
        self.units
            .iter()
            .filter(|[one, other]| (one.0, other.0) == (left.index, right.index))
            .filter_map(|[one, other]| Some((one.1, listed.get(&other.1)?.clone())))
            .collect()
    }

    fn stretches(&mut self, left: View, right: View) -> Shared {
        let places = self.places(left, right);
        let mut shared = Shared::new();
        for (index, segment) in left.order.segments.iter().enumerate() {
            let mut stretches = Vec::<Stretch>::new();
            for at in segment.places.clone() {
                let found = places.get(&left.order.places[at].unit);
                for &other in found.into_iter().flatten() {
                    let segments = [index, right.order.segment_index(other)];
                    *shared.entry(segments).or_default() += 1;
                    let [one, two] = [left.place(at), right.place(other)];
                    if self.clusters.decisions.states(one, two) {
                        continue;
                    }
                    let last = stretches.iter_mut().rev().find(|stretch| {
                        stretch.left.end == at
                            && stretch.right.end == other
                            && left.order.follows(at)
                            && right.order.follows(other)
                    });
                    if let Some(stretch) = last {
                        stretch.left.end += 1;
                        stretch.right.end += 1;
                    } else {
                        stretches.push(Stretch {
                            left: at..at + 1,
                            right: other..other + 1,
                        });
                    }
                }
            }
            for mut stretch in stretches {
                let (open, more) = self.grow(&mut stretch, left, right);
                let segments = [index, right.order.segment_index(stretch.right.start)];
                *shared.entry(segments).or_default() += more;
                self.statements.insert(format!(
                    "{} <=> {}",
                    left.range(&stretch.left, open),
                    right.range(&stretch.right, open)
                ));
            }
        }
        shared
    }

    /// A list that only counts what is out so far goes on for as long as the other one does. Tells
    /// whether neither has an end, and how many places it added.
    fn grow(&self, stretch: &mut Stretch, left: View, right: View) -> (bool, usize) {
        let ends = stretch.left.end == left.order.places.len();
        let others_end = stretch.right.end == right.order.places.len();
        if left.list.open && right.list.open && ends && others_end {
            return (true, 0);
        }
        let more = if left.list.open && ends {
            self.free(right, &stretch.right, left.entry)
        } else if right.list.open && others_end {
            self.free(left, &stretch.left, right.entry)
        } else {
            0
        };
        stretch.left.end += more;
        stretch.right.end += more;
        (false, more)
    }

    /// Counts the places after a range, up to the end of its segment, that the other source has
    /// nothing else for.
    fn free(&self, view: View, range: &Range<usize>, other: u32) -> usize {
        let nodes = self.clusters.nodes;
        let slot = nodes.catalog.get(other).slot();
        let end = view.order.segment(range.start).places.end;
        (range.end..end)
            .take_while(|&at| {
                let node = nodes.unit(view.entry, view.index, view.order.places[at].unit);
                let mut same = self.clusters.of(node);
                view.order.follows(at) && same.all(|node| nodes.slot(node) != slot)
            })
            .count()
    }

    /// Writes the segments or whole entries that have the same units.
    fn segments(&mut self, left: View, right: View, shared: &Shared) {
        let segments = left.order.segments.iter().enumerate();
        for (index, segment) in segments.filter(|(_, segment)| !segment.extra) {
            let with = shared.range([index, 0]..[index + 1, 0]);
            let most = with.max_by_key(|(_, count)| **count);
            let Some((&[_, other], &count)) = most else {
                continue;
            };
            let other = &right.order.segments[other];
            let covers = |view: View, segment: &Segment| {
                view.list.open || count * OF >= segment.places.len() * SAME
            };
            if other.extra || !covers(left, segment) || !covers(right, other) {
                continue;
            }
            let (one, two) = (left.segment(segment), right.segment(other));
            let whole = [left, right].map(|view| view.regular().then(|| quote(view.root)));
            if let (Some(one), Some(two)) = (&one, &two) {
                self.statements.insert(format!("{one} <=> {two}"));
            } else if !self.whole
                && let [Some(one), Some(two)] = &whole
            {
                self.statements.insert(format!("{one} <=> {two}"));
            }
            let [one_whole, two_whole] = whole;
            let mixed = match (one_whole, two_whole) {
                _ if self.whole => None,
                (Some(whole), None) => two.map(|two| (whole, two)),
                (None, Some(whole)) => one.map(|one| (one, whole)),
                _ => None,
            };
            self.statements
                .extend(mixed.map(|(one, two)| format!("{one} <=> {two}")));
        }
    }
}

impl View<'_> {
    fn place(&self, at: usize) -> Address {
        Address {
            entry: self.entry,
            list: self.index,
            order: self.rank,
            place: at,
        }
    }

    /// Whether the only segment besides extras stands for the entry as a whole.
    fn regular(&self) -> bool {
        let segments = self.order.segments.iter();
        segments.filter(|segment| !segment.extra).count() == 1
    }

    fn segment(&self, segment: &Segment) -> Option<String> {
        let target = self.list.coarse.as_ref()?;
        Some(selection(self.root, target, &segment.at, None))
    }

    fn range(&self, places: &Range<usize>, open: bool) -> String {
        let first = self.order.places[places.start].number;
        let last = first + places.len() as i64 - 1;
        let at = &self.order.segment(places.start).at;
        let numbers = numbers(first, (!open).then_some(last));
        selection(self.root, &self.list.target, at, Some(numbers))
    }
}
