use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use trakkin_mappings_language::{Coordinates, Identifier, NativeRef};

use super::{
    DimensionRole, Observation, TargetDescriptor, Unit, UnitDetails, native_parts, observation_key,
    structure::{build_structure, dimensions},
};
use crate::storage::ObservationReader;

const PAGE_SIZE: usize = 1000;

#[derive(Debug)]
pub struct AlignmentPage {
    pub revision: i64,
    pub complete: bool,
    pub dimensions: &'static [(&'static str, DimensionRole)],
    pub views: Vec<AlignmentView>,
    pub rows: Vec<AlignmentRow>,
    pub next: Option<String>,
}

#[derive(Debug)]
pub struct AlignmentView {
    pub context: Coordinates,
    pub offset: usize,
}

#[derive(Debug)]
pub struct AlignmentRow {
    pub reference: Option<NativeRef>,
    pub native_id: Option<String>,
    pub context: Coordinates,
    pub coordinates: Coordinates,
    pub detail: Option<UnitDetails>,
    pub listing: Option<UnitDetails>,
}

impl AlignmentRow {
    fn new(mut unit: Unit, dimensions: &[(Identifier, DimensionRole)]) -> Self {
        let mut context = Coordinates::new();
        for (name, role) in dimensions {
            if *role == DimensionRole::View
                && let Some(value) = unit.at.remove(name)
            {
                context.insert(name.clone(), value);
            }
        }
        Self {
            reference: unit.reference,
            native_id: unit.native_id,
            context,
            coordinates: unit.at,
            detail: None,
            listing: unit.details.known(),
        }
    }
}

fn view_offsets(units: &[Unit], descriptor: &TargetDescriptor) -> Vec<AlignmentView> {
    let names = descriptor
        .dimensions
        .iter()
        .filter_map(|&(name, role)| (role == DimensionRole::View).then_some(name))
        .collect::<Vec<_>>();
    if names.is_empty() {
        return Vec::new();
    }
    let mut views = Vec::new();
    let mut offset = 0;
    for group in units.chunk_by(|a, b| names.iter().all(|&name| a.at.get(name) == b.at.get(name))) {
        let context = names
            .iter()
            .filter_map(|&name| group[0].at.get_key_value(name))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        views.push(AlignmentView { context, offset });
        offset += group.len();
    }
    views.sort_by_key(|view| {
        view.context
            .get(names[0])
            .map_or(usize::MAX, |value| descriptor.view_rank(value))
    });
    views
}

pub fn page(
    reader: &mut ObservationReader<'_>,
    reference: &NativeRef,
    target: &Identifier,
    cursor: Option<&str>,
) -> Result<AlignmentPage> {
    let offset = cursor
        .map(str::parse::<usize>)
        .transpose()
        .context("Invalid alignment offset")?;
    ensure!(
        offset.is_none_or(|offset| offset <= 500_000),
        "Alignment offset is too large"
    );
    let (source, native_kind, id) = native_parts(reference)?;
    let namespace = source.namespace;
    let revision = reader.revisions(namespace)?.0;
    let record = reader
        .get(namespace, &source.key(native_kind, id)?)?
        .context("No saved native observation")?;
    let observation = Observation::project(reference, &record)?;
    let descriptor = source
        .projection
        .target(observation.kind.unwrap_or(native_kind), target.as_str())
        .context("unknown target")?;
    let structure = build_structure(reader, &observation, &record, target)?;
    let views = view_offsets(&structure.units, &descriptor);
    let offset = offset.unwrap_or_else(|| views.first().map_or(0, |view| view.offset));
    let end = views
        .iter()
        .map(|view| view.offset)
        .filter(|&start| start > offset)
        .min()
        .unwrap_or(structure.units.len());
    let next = (end > offset + PAGE_SIZE).then(|| (offset + PAGE_SIZE).to_string());
    let dimensions = dimensions(descriptor.dimensions);
    let mut rows = structure
        .units
        .into_iter()
        .skip(offset)
        .take(PAGE_SIZE.min(end.saturating_sub(offset)))
        .map(|unit| AlignmentRow::new(unit, &dimensions))
        .collect::<Vec<_>>();

    let keys = rows
        .iter()
        .filter_map(|row| {
            let reference = row
                .reference
                .as_ref()
                .filter(|member| member.namespace() == namespace)?;
            observation_key(reference).ok()
        })
        .collect::<BTreeSet<_>>();
    let keys = keys.iter().map(String::as_str).collect::<Vec<_>>();
    let details = reader
        .get_many(namespace, &keys)?
        .into_iter()
        .filter(|record| !record.deleted)
        .map(|record| (record.key.clone(), record))
        .collect::<BTreeMap<_, _>>();
    for row in &mut rows {
        row.detail = row
            .reference
            .as_ref()
            .filter(|member| member.namespace() == namespace)
            .and_then(|member| {
                let key = observation_key(member).ok()?;
                let detail = details.get(&key)?;
                Observation::project(member, detail).ok()?;
                source.projection.member_details(detail)
            });
        if row.listing == row.detail {
            row.listing = None;
        }
    }
    Ok(AlignmentPage {
        revision,
        complete: structure.complete,
        dimensions: descriptor.dimensions,
        views,
        rows,
        next,
    })
}
