use std::{
    collections::{BTreeMap, HashMap, HashSet},
    num::NonZeroUsize,
    ops::Range,
};

use anyhow::Result;
use chrono::{Datelike, NaiveDate};
use trakkin_mappings_language::{Coordinates, Identifier};
use trakkin_mappings_source::{
    projection::{
        DimensionRole, Shape, Structure, TargetDescriptor, UnitDetails, matching_title, selector,
        structure,
    },
    storage::{ObservationReader, with_observation_batches},
};

use crate::{
    Progress,
    catalog::{Catalog, Entry, TitleKey, fingerprint, title_key},
    run::Step,
};

const BATCH: usize = 8;
const SHORTEST_TITLE: usize = 4;

/// A title that this many lists use, such as "Pilot", is common.
const COMMON_TITLE: u32 = 20;

/// The units of one entry, such as its episodes, in every order the source keeps.
pub(crate) struct List {
    pub target: Identifier,
    /// The target that counts whole segments, such as seasons.
    pub coarse: Option<Identifier>,
    pub units: Vec<Unit>,
    /// The first order is the one that is compared. The others follow from it.
    pub orders: Vec<Order>,
    /// The source only counts what is out so far, so the end is unknown.
    pub open: bool,
}

#[derive(Default)]
pub(crate) struct Unit {
    pub day: Option<i32>,
    /// The titles that no other unit of the list resembles.
    pub titles: Vec<TitleKey>,
    /// The number in a title that says nothing else.
    pub counter: Option<i64>,
}

#[derive(Default)]
pub(crate) struct Order {
    pub segments: Vec<Segment>,
    pub places: Vec<Place>,
}

/// A part of a list with its own numbering, such as a season.
pub(crate) struct Segment {
    pub at: Coordinates,
    pub extra: bool,
    pub places: Range<usize>,
}

#[derive(Clone, Copy)]
pub(crate) struct Place {
    pub number: i64,
    pub unit: u32,
}

/// The lists of the entries that have something to be compared with.
#[derive(Default)]
pub(crate) struct Lists {
    entries: HashMap<u32, Vec<List>>,
    /// Titles that say where a unit is, but not which work it belongs to.
    pub common: HashSet<TitleKey>,
}

impl Lists {
    pub fn load(
        url: &str,
        connections: NonZeroUsize,
        catalog: &Catalog,
        wanted: &[u32],
        step: &Step<'_>,
    ) -> Result<Self> {
        let mut entries = HashMap::with_capacity(wanted.len());
        with_observation_batches(
            url,
            connections,
            wanted.chunks(BATCH),
            |reader, batch| {
                batch
                    .iter()
                    .map(|&index| Ok((index, read(reader, catalog.get(index))?)))
                    .collect::<Result<Vec<_>>>()
            },
            |batch| {
                entries.extend(batch);
                step(Progress::Listing(entries.len(), wanted.len()))
            },
        )?;
        let common = common_titles(entries.values().flatten());
        Ok(Self { entries, common })
    }

    pub fn of(&self, entry: u32) -> &[List] {
        self.entries.get(&entry).map_or(&[], Vec::as_slice)
    }
}

impl List {
    pub fn new(entry: &Entry, structure: &Structure, descriptor: &TargetDescriptor) -> Self {
        let dimension = |role| {
            descriptor
                .dimensions
                .iter()
                .find_map(|(name, found)| (*found == role).then_some(*name))
        };
        let view = dimension(DimensionRole::View);
        let ordinal = dimension(DimensionRole::Ordinal).expect("a list is numbered");
        let mut listed = BTreeMap::<_, Vec<_>>::new();
        for unit in &structure.units {
            let name = view.and_then(|view| unit.at.get(view));
            let rank = name.map_or(0, |name| descriptor.view_rank(name));
            listed.entry((rank, name)).or_default().push(unit);
        }
        let mut list = Self {
            target: structure.target.clone(),
            coarse: coarse(entry, descriptor),
            units: Vec::new(),
            orders: Vec::new(),
            open: entry.shape == Shape::Run && !structure.complete && structure.announced.is_none(),
        };
        let mut known = HashMap::new();
        let mut details = Vec::new();
        for units in listed.into_values() {
            let first = list.orders.is_empty();
            let mut order = Order::default();
            for unit in units {
                let mut at = unit.at.clone();
                let number = at.remove(ordinal).and_then(|number| number.parse().ok());
                let id = unit.reference.as_ref().map(|id| fingerprint(id.as_str()));
                let index = if first {
                    Some(details.len() as u32)
                } else {
                    id.and_then(|id| known.get(&id).copied())
                };
                let (Some(number), Some(index)) = (number, index) else {
                    continue;
                };
                if order.push(
                    at,
                    descriptor,
                    Place {
                        number,
                        unit: index,
                    },
                ) && first
                {
                    details.push(&unit.details);
                    known.extend(id.map(|id| (id, index)));
                }
            }
            if !order.places.is_empty() {
                list.orders.push(order);
            }
        }
        list.units = units(&details);
        if entry.shape == Shape::Run {
            let least = structure.announced.unwrap_or(u64::from(list.open));
            list.extend(least as usize);
            list.fill(entry);
        }
        list
    }

    /// How many units are part of the work itself rather than extras.
    pub fn regular(&self) -> usize {
        let segments = self.orders.first().map_or(&[][..], |order| &order.segments);
        segments
            .iter()
            .filter(|segment| !segment.extra)
            .map(|segment| segment.places.len())
            .sum()
    }

    /// Adds units that are announced but not listed yet.
    pub fn extend(&mut self, length: usize) {
        while self.units.len() < length {
            if self.orders.is_empty() {
                self.orders.push(Order::default());
            }
            let order = &mut self.orders[0];
            let number = order.places.last().map_or(1, |place| place.number + 1);
            let unit = self.units.len() as u32;
            if order.segments.is_empty() {
                order.segments.push(Segment {
                    at: Coordinates::new(),
                    extra: false,
                    places: 0..0,
                });
            }
            order.segments[0].places.end += 1;
            order.places.push(Place { number, unit });
            self.units.push(Unit::default());
        }
    }

    /// What the entry says about itself also describes its first and last unit.
    fn fill(&mut self, entry: &Entry) {
        if let Some(unit) = self.units.first_mut() {
            unit.day = unit.day.or(entry.first);
            if entry.single() {
                for name in &entry.names {
                    unit.titles.push(name.key);
                    unit.titles.extend(&name.suffixes);
                }
            }
        }
        if !self.open
            && let Some(unit) = self.units.last_mut()
        {
            unit.day = unit.day.or(entry.last);
        }
    }
}

impl Segment {
    /// Whether two services give a segment the same name, apart from the order it is in. Lists
    /// without segments are all named the same.
    pub fn named_like(&self, other: &Self) -> bool {
        let shared = |a: &Self, b: &Self| {
            a.at.iter()
                .filter(|(name, _)| b.at.contains_key(*name))
                .map(|(_, value)| value.clone())
                .collect::<Vec<_>>()
        };
        let own = shared(self, other);
        own == shared(other, self) && (!own.is_empty() || self.at.len() == other.at.len())
    }
}

impl Order {
    pub fn segment(&self, at: usize) -> &Segment {
        &self.segments[self.segment_index(at)]
    }

    pub fn segment_index(&self, at: usize) -> usize {
        self.segments
            .partition_point(|segment| segment.places.end <= at)
    }

    /// Whether a place has the number after the place before it.
    pub fn follows(&self, at: usize) -> bool {
        at > self.segment(at).places.start
            && self.places[at - 1].number + 1 == self.places[at].number
    }

    /// Adds the next place unless its number is already taken.
    fn push(&mut self, at: Coordinates, descriptor: &TargetDescriptor, place: Place) -> bool {
        let end = self.places.len();
        match self.segments.last_mut().filter(|last| last.at == at) {
            Some(_) if self.places[end - 1].number == place.number => return false,
            Some(segment) => segment.places.end += 1,
            None => self.segments.push(Segment {
                extra: descriptor.extra(&at),
                at,
                places: end..end + 1,
            }),
        }
        self.places.push(place);
        true
    }
}

fn read(reader: &mut ObservationReader<'_>, entry: &Entry) -> Result<Vec<List>> {
    entry
        .targets
        .iter()
        .filter(|(_, target)| target.comparable)
        .map(|(target, _)| {
            let structure = structure(reader, &entry.reference, target)?;
            let descriptor = descriptor(entry, target);
            Ok(List::new(entry, &structure, &descriptor))
        })
        .collect()
}

fn descriptor(entry: &Entry, target: &Identifier) -> TargetDescriptor {
    selector(&entry.reference, target.as_str()).expect("an indexed target is described")
}

/// Finds the target that numbers the segments, such as season for episode.
fn coarse(entry: &Entry, fine: &TargetDescriptor) -> Option<Identifier> {
    let segments = |descriptor: &TargetDescriptor| {
        descriptor
            .dimensions
            .iter()
            .filter(|(_, role)| *role != DimensionRole::Ordinal)
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
    };
    let wanted = segments(fine);
    entry.targets.iter().find_map(|(target, _)| {
        let mut names = segments(&descriptor(entry, target));
        names.push(target.as_str());
        (names == wanted).then(|| target.clone())
    })
}

fn units(details: &[&UnitDetails]) -> Vec<Unit> {
    let titles = details
        .iter()
        .map(|unit| {
            unit.titles
                .iter()
                .map(|title| matching_title(title))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut patterns = HashMap::<String, u32>::new();
    for title in titles.iter().flatten() {
        *patterns.entry(pattern(title)).or_default() += 1;
    }
    details
        .iter()
        .zip(&titles)
        .map(|(unit, titles)| {
            let (distinct, repeated): (Vec<_>, Vec<_>) = titles.iter().partition(|title| {
                let pattern = pattern(title);
                patterns[&pattern] == 1 && telling(&pattern)
            });
            Unit {
                day: unit.date.as_deref().and_then(day),
                counter: distinct
                    .is_empty()
                    .then(|| repeated.iter().find_map(|title| counter(title)))
                    .flatten(),
                titles: distinct
                    .into_iter()
                    .filter_map(|title| title_key(title))
                    .collect(),
            }
        })
        .collect()
}

fn common_titles<'a>(lists: impl Iterator<Item = &'a List>) -> HashSet<TitleKey> {
    let mut uses = HashMap::<TitleKey, u32>::new();
    for title in lists
        .flat_map(|list| &list.units)
        .flat_map(|unit| &unit.titles)
    {
        *uses.entry(*title).or_default() += 1;
    }
    let common = uses.into_iter().filter(|(_, count)| *count >= COMMON_TITLE);
    common.map(|(title, _)| title).collect()
}

fn pattern(title: &str) -> String {
    title
        .chars()
        .filter(|c| !c.is_numeric() && *c != ' ')
        .collect()
}

/// Scripts without letters say as much in two characters as others do in four.
fn telling(pattern: &str) -> bool {
    let length = pattern.chars().count();
    length >= SHORTEST_TITLE || (length >= 2 && !pattern.contains(|c: char| c < '\u{2e80}'))
}

fn counter(title: &str) -> Option<i64> {
    title
        .rsplit(|c: char| !c.is_ascii_digit())
        .find(|digits| !digits.is_empty())
        .and_then(|digits| digits.parse().ok())
}

fn day(date: &str) -> Option<i32> {
    let date = NaiveDate::parse_from_str(date.get(..10)?, "%Y-%m-%d").ok()?;
    Some(date.num_days_from_ce())
}
