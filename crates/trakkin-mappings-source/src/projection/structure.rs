use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::Value;
use trakkin_mappings_language::{Coordinates, Identifier, NativeRef};

use super::{DimensionRole, Observation, State, native_parts, observation_key, release_date};
use crate::storage::{ObservationReader, Record};

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Structure {
    pub root: NativeRef,
    pub target: Identifier,
    pub complete: bool,
    /// How many units the source announces, which can be more than it lists so far.
    pub announced: Option<u64>,
    pub units: Vec<Unit>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Unit {
    pub at: Coordinates,
    pub reference: Option<NativeRef>,
    pub native_id: Option<String>,
    #[serde(flatten)]
    pub details: UnitDetails,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct UnitDetails {
    pub titles: Vec<String>,
    pub date: Option<String>,
    pub duration_seconds: Option<u64>,
}

impl UnitDetails {
    pub fn from_fields(
        value: &Value,
        title_fields: &[&str],
        date: Option<&str>,
        duration_seconds: Option<u64>,
    ) -> Self {
        let mut seen = BTreeSet::new();
        let titles = title_fields
            .iter()
            .filter_map(|&key| value[key].as_str())
            .filter(|title| !title.trim().is_empty())
            .map(|title| title.chars().take(256).collect::<String>())
            .filter(|title| seen.insert(title.clone()))
            .collect();
        Self {
            titles,
            date: date.and_then(release_date).map(str::to_owned),
            duration_seconds: duration_seconds.filter(|&seconds| seconds > 0),
        }
    }

    pub fn known(self) -> Option<Self> {
        (!self.titles.is_empty() || self.date.is_some() || self.duration_seconds.is_some())
            .then_some(self)
    }
}

impl Unit {
    pub fn new(at: Coordinates) -> Self {
        Self {
            at,
            reference: None,
            native_id: None,
            details: UnitDetails::default(),
        }
    }
}

pub fn coords(values: &[(&str, String)]) -> Coordinates {
    values
        .iter()
        .map(|(name, value)| (name.parse().expect("native dimension"), value.clone()))
        .collect()
}

pub fn sequence(target: &Identifier, count: u64) -> Result<Vec<Unit>> {
    ensure!(count <= 200_000, "native structure exceeds unit limit");
    Ok((1..=count)
        .map(|n| Unit::new(BTreeMap::from([(target.clone(), n.to_string())])))
        .collect())
}

pub fn structure(
    reader: &mut ObservationReader<'_>,
    reference: &NativeRef,
    target: &Identifier,
) -> Result<Structure> {
    let key = observation_key(reference)?;
    let record = reader
        .get(reference.namespace(), &key)?
        .context("no saved native observation")?;
    let observation = Observation::project(reference, &record)?;
    build_structure(reader, &observation, &record, target)
}

pub(super) fn build_structure(
    reader: &mut ObservationReader<'_>,
    observation: &Observation<'_>,
    record: &Record,
    target: &Identifier,
) -> Result<Structure> {
    let reference = observation.reference;
    ensure!(
        observation.state == State::Present,
        "native record is not present: {reference}"
    );
    let (source, native_kind, _) = native_parts(reference)?;
    let descriptor = source
        .projection
        .target(observation.kind.unwrap_or(native_kind), target.as_str())
        .context("unknown target")?;
    let (complete, mut units) = source
        .projection
        .structure(reader, observation, record, target)?;
    let dimensions = dimensions(descriptor.dimensions);
    units.sort_by(|left, right| {
        dimensions
            .iter()
            .map(|(name, role)| {
                let a = left.at.get(name);
                let b = right.at.get(name);
                if *role == DimensionRole::View {
                    return a.cmp(&b);
                }
                let number =
                    |value: Option<&String>| value.and_then(|value| value.parse::<i64>().ok());
                number(a).cmp(&number(b)).then_with(|| a.cmp(&b))
            })
            .find(|order| !order.is_eq())
            .unwrap_or(Ordering::Equal)
    });
    Ok(Structure {
        root: reference.clone(),
        target: target.clone(),
        complete,
        announced: observation.counts.get(target.as_str()).copied(),
        units,
    })
}

pub(super) fn dimensions(fields: &[(&str, DimensionRole)]) -> Vec<(Identifier, DimensionRole)> {
    let mut dimensions = fields
        .iter()
        .map(|(name, role)| (name.parse().expect("native dimension"), *role))
        .collect::<Vec<_>>();
    dimensions.sort_by_key(|(_, role)| *role);
    dimensions
}
