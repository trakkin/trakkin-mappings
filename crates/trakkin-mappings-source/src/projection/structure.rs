use std::{cmp::Ordering, collections::BTreeMap};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use trakkin_mappings_language::{Coordinates, Identifier, NativeRef};

use super::{Observation, State, native_parts, observation_key};
use crate::storage::{ObservationReader, Record};

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Structure {
    pub root: NativeRef,
    pub target: Identifier,
    pub complete: bool,
    pub units: Vec<Unit>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Unit {
    pub at: Coordinates,
    pub reference: Option<NativeRef>,
}

impl Unit {
    pub fn new(at: Coordinates) -> Self {
        Self {
            at,
            reference: None,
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
    build_structure(&observation, &record, target)
}

pub(super) fn build_structure(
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
    let (complete, mut units) = source.projection.structure(observation, record, target)?;
    let dimensions = descriptor
        .dimensions
        .iter()
        .map(|name| name.parse().expect("native dimension"))
        .collect::<Vec<Identifier>>();
    units.sort_by(|left, right| {
        dimensions
            .iter()
            .map(|name| {
                let a = left.at.get(name);
                let b = right.at.get(name);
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
        units,
    })
}
