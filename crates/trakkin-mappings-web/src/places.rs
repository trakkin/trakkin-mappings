use std::{
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
};

use num_traits::{FromPrimitive, ToPrimitive};
use serde::{Deserialize, Serialize};
use trakkin_mappings_language::{
    Coordinates, Domain, Fragment, Identifier, Interval, NativeRef, Record,
};
use trakkin_mappings_source::{
    projection::{
        DimensionRole, Outline, Path, capitalized, coordinate_label, coordinate_name, selector,
    },
    storage::catalog::{NativeDocument, NativeEntry},
};

pub(crate) const SEPARATOR: &str = " \u{00b7} ";

const MOST_POSITIONS: usize = 20_000;

pub(crate) type Entries = BTreeMap<NativeRef, NativeEntry>;

/// Consecutive positions of an entry, open-ended without a last one.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct Place {
    pub within: String,
    pub unit: String,
    pub first: String,
    #[schema(required = true)]
    pub last: Option<String>,
}

/// The positions of an interval that share everything but their last coordinate.
pub(crate) struct Stretch<'a> {
    pub reference: &'a NativeRef,
    pub view: Coordinates,
    pub rank: usize,
    pub within: Path,
    pub values: Values,
    dimension: Identifier,
}

#[derive(Clone, PartialEq)]
pub(crate) enum Values {
    One(String),
    Numbers(i64, Option<i64>),
}

impl Place {
    pub fn new(interval: &Interval, entries: &Entries) -> Option<Self> {
        let stretch = Stretch::new(interval)?;
        Some(stretch.place(&stretch.values, entries))
    }

    pub fn within(
        within: String,
        reference: &NativeRef,
        document: Option<&NativeDocument>,
        dimension: &str,
        first: String,
        last: Option<String>,
    ) -> Self {
        let name =
            coordinate_name(reference, dimension, &first).filter(|_| last.as_ref() == Some(&first));
        Self {
            within,
            unit: match name {
                Some(_) => String::new(),
                None => unit(document, dimension),
            },
            first: name.map_or(first, str::to_owned),
            last: name.map_or(last, |name| Some(name.to_owned())),
        }
    }

    pub fn count(&self) -> Option<usize> {
        let (first, last) = self.numbers()?;
        (last - first + 1).try_into().ok()
    }

    pub fn follows(&self, previous: &Self) -> bool {
        self.within == previous.within
            && self.unit == previous.unit
            && self
                .numbers()
                .zip(previous.numbers())
                .is_some_and(|((first, _), (_, last))| first == last + 1)
    }

    fn numbers(&self) -> Option<(i64, i64)> {
        Some((self.first.parse().ok()?, self.last.as_ref()?.parse().ok()?))
    }
}

impl<'a> Stretch<'a> {
    pub fn new(interval: &'a Interval) -> Option<Self> {
        let (reference, target, at, axis) = match &interval.domain {
            Domain::Id(_) => return None,
            Domain::Axis {
                root,
                target,
                axis,
                at,
            } => (root, target, at, Some(axis)),
            Domain::Point { root, target, at } => (root, target, at, None),
        };
        let descriptor = selector(reference, target.as_str());
        let mut view = Coordinates::new();
        let mut within = Path::new();
        let mut rank = 0;
        let mut others = at.clone();
        for (name, role) in descriptor.iter().flat_map(|target| target.dimensions) {
            let Some((name, value)) = others.remove_entry(*name) else {
                continue;
            };
            if *role == DimensionRole::View {
                rank += descriptor.map_or(0, |target| target.view_rank(&value));
                view.insert(name, value);
            } else {
                within.push((name, value));
            }
        }
        within.extend(others);
        let (dimension, values) = match axis {
            Some(axis) => {
                let (first, last) = numbers(interval)?;
                (axis.clone(), Values::Numbers(first, last))
            }
            None => {
                let (dimension, value) = within.pop()?;
                (dimension, Values::One(value))
            }
        };
        Some(Self {
            reference,
            view,
            rank,
            within,
            values,
            dimension,
        })
    }

    /// Whether both differ in nothing but their last coordinate.
    pub fn beside(&self, other: &Self) -> bool {
        self.reference == other.reference
            && self.view == other.view
            && self.within == other.within
            && self.dimension == other.dimension
    }

    pub fn path(&self, value: &str) -> Path {
        let mut path = self.within.clone();
        path.push((self.dimension.clone(), value.to_owned()));
        path
    }

    pub fn each(&self, values: &Values, outline: &Outline) -> Vec<Values> {
        match values {
            Values::One(_) => vec![values.clone()],
            Values::Numbers(first, last) => {
                let last = last.or_else(|| outline.last(&self.path("")));
                (*first..=last.unwrap_or(i64::MIN))
                    .take(MOST_POSITIONS)
                    .map(|number| Values::Numbers(number, Some(number)))
                    .collect()
            }
        }
    }

    /// The positions here that a single position of a fragment's origin aligns with.
    pub fn reached(&self, from: &Values, fragment: &Fragment) -> Option<Values> {
        let (Values::Numbers(..), Values::Numbers(first, Some(last))) = (&self.values, from) else {
            return Some(self.values.clone());
        };
        let start = FromPrimitive::from_i64(*first)?;
        let end = FromPrimitive::from_i64(last.checked_add(1)?)?;
        let end = match &fragment.origin.upper {
            Some(upper) if *upper < end => upper,
            _ => &end,
        };
        let (first, last) = numbers(&Interval {
            domain: fragment.target.domain.clone(),
            lower: fragment.map((&fragment.origin.lower).max(&start)),
            upper: Some(fragment.map(end)),
        })?;
        Some(Values::Numbers(first, last))
    }

    /// The places of numbers along the last coordinate, joined where they are consecutive.
    pub fn places(&self, numbers: &BTreeSet<i64>, entries: &Entries) -> Vec<Place> {
        let numbers = numbers.iter().copied().collect::<Vec<_>>();
        numbers
            .chunk_by(|previous, next| previous + 1 == *next)
            .map(|run| {
                let values = Values::Numbers(run[0], run.last().copied());
                self.place(&values, entries)
            })
            .collect()
    }

    pub fn place(&self, values: &Values, entries: &Entries) -> Place {
        let label = |(name, value): (&Identifier, &String)| {
            coordinate_label(self.reference, name.as_str(), value)
        };
        let view = self.view.iter().filter(|_| self.rank > 0).map(label);
        let within = self.within.iter().map(|(name, value)| label((name, value)));
        let document = document(entries, self.reference);
        let (first, last) = match values {
            Values::One(value) => (value.clone(), Some(value.clone())),
            Values::Numbers(first, last) => (first.to_string(), last.map(|last| last.to_string())),
        };
        let within = view.chain(within).collect::<Vec<_>>().join(SEPARATOR);
        let dimension = self.dimension.as_str();
        Place::within(within, self.reference, document, dimension, first, last)
    }
}

impl Values {
    pub fn first(&self) -> String {
        match self {
            Self::One(value) => value.clone(),
            Self::Numbers(first, _) => first.to_string(),
        }
    }

    pub fn numbers(&self) -> Option<RangeInclusive<i64>> {
        match self {
            Self::One(value) => value.parse().ok().map(|number| number..=number),
            Self::Numbers(first, last) => last.map(|last| *first..=last),
        }
    }
}

/// The entries that mappings connect.
pub(crate) fn roots<'a>(records: impl IntoIterator<Item = &'a Record>) -> Vec<&'a NativeRef> {
    records
        .into_iter()
        .flat_map(|record| record.statement().selections())
        .map(|selection| &selection.root)
        .collect()
}

pub(crate) fn document<'a>(
    entries: &'a Entries,
    reference: &NativeRef,
) -> Option<&'a NativeDocument> {
    entries.get(reference)?.document.as_ref()
}

/// The word before a position, unless the entry has only one kind of them.
pub(crate) fn unit(document: Option<&NativeDocument>, dimension: &str) -> String {
    let targets = targets(document).map(|(_, fields)| fields);
    let targets = targets.collect::<Vec<_>>();
    let innermost = targets
        .iter()
        .filter(|target| {
            !targets
                .iter()
                .any(|other| other.len() > target.len() && other.starts_with(target))
        })
        .collect::<Vec<_>>();
    match innermost.as_slice() {
        [only] if only.last() == Some(&dimension) => String::new(),
        _ => capitalized(dimension),
    }
}

/// The targets of an entry, each with the dimensions that lead to its parts.
pub(crate) fn targets(
    document: Option<&NativeDocument>,
) -> impl Iterator<Item = (&str, Vec<&'static str>)> {
    document.into_iter().flat_map(|document| {
        document.targets.iter().filter_map(|target| {
            let descriptor = document.target(target)?;
            let dimensions = descriptor.dimensions.iter();
            let fields = dimensions
                .filter(|(_, role)| *role != DimensionRole::View)
                .map(|(name, _)| *name)
                .collect();
            Some((target.as_str(), fields))
        })
    })
}

fn numbers(interval: &Interval) -> Option<(i64, Option<i64>)> {
    let first = interval.lower.floor().to_i64()?;
    let last = match &interval.upper {
        Some(upper) => Some(upper.ceil().to_i64()? - 1),
        None => None,
    };
    Some((first, last))
}
