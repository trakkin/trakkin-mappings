use std::collections::HashMap;

use anyhow::{Context, Result};
use trakkin_mappings_language::{Coordinates, Identifier, NativeRef};

use super::{
    DimensionRole, Observation, UnitDetails, native_parts,
    structure::{build_structure, dimensions},
};
use crate::storage::ObservationReader;

pub type Path = Vec<(Identifier, String)>;

#[derive(Debug, Default)]
pub struct Outline {
    pub views: Vec<Coordinates>,
    pub view: Coordinates,
    pub incomplete: bool,
    pub parts: Vec<Part>,
    extras: Vec<(&'static str, &'static str)>,
    positions: HashMap<Path, usize>,
}

#[derive(Debug)]
pub struct Part {
    pub dimension: Identifier,
    pub value: String,
    pub extra: bool,
    /// Whether mappings are expected to cover this position.
    pub regular: bool,
    pub details: UnitDetails,
    pub parent: Option<usize>,
    pub parts: Vec<usize>,
}

impl Outline {
    /// Reads the parts in the chosen view, or in the preferred one if none is chosen.
    pub fn read(
        reader: &mut ObservationReader<'_>,
        reference: &NativeRef,
        chosen: impl Fn(&Coordinates) -> bool,
    ) -> Result<Self> {
        let (source, native_kind, id) = native_parts(reference)?;
        let record = reader
            .get(source.namespace, &source.key(native_kind, id)?)?
            .context("no saved native observation")?;
        let observation = Observation::project(reference, &record)?;
        let kind = observation.kind.unwrap_or(native_kind);
        let mut outline = Self::default();
        let mut found = Vec::new();
        let mut ranks = Vec::new();
        for target in source.projection.targets(kind) {
            let descriptor = source
                .projection
                .target(kind, target)
                .context("unknown target")?;
            let Ok(structure) = build_structure(reader, &observation, &record, &target.parse()?)
            else {
                outline.incomplete = true;
                continue;
            };
            outline.extras.extend(descriptor.extras);
            let dimensions = dimensions(descriptor.dimensions);
            for mut unit in structure.units {
                let mut context = Coordinates::new();
                let mut path = Path::new();
                for (name, role) in &dimensions {
                    let Some(value) = unit.at.remove(name) else {
                        continue;
                    };
                    if *role == DimensionRole::View {
                        context.insert(name.clone(), value);
                    } else {
                        path.push((name.clone(), value));
                    }
                }
                if !context.is_empty() && !outline.views.contains(&context) {
                    let rank = context.values().map(|value| descriptor.view_rank(value));
                    ranks.push((rank.collect::<Vec<_>>(), context.clone()));
                    outline.views.push(context.clone());
                }
                let regular = descriptor.comparable
                    && !path
                        .iter()
                        .any(|(name, value)| outline.is_extra(name, value));
                found.push((context, path, regular, unit.details));
            }
        }
        ranks.sort();
        outline.views = ranks.into_iter().map(|(_, view)| view).collect();
        let view = outline.views.iter().find(|view| chosen(view));
        outline.view = view.or(outline.views.first()).cloned().unwrap_or_default();
        for (context, path, regular, details) in found {
            if context.is_empty() || context == outline.view {
                let part = outline.insert(&path);
                let part = &mut outline.parts[part];
                part.regular = regular;
                part.details = details;
            }
        }
        outline.sort();
        Ok(outline)
    }

    pub fn find(&self, path: &Path) -> Option<usize> {
        self.positions.get(path).copied()
    }

    pub fn last(&self, path: &Path) -> Option<i64> {
        let ((dimension, _), within) = path.split_last()?;
        let parts = if within.is_empty() {
            self.roots()
        } else {
            self.parts[self.positions.get(within).copied()?]
                .parts
                .clone()
        };
        parts
            .into_iter()
            .map(|part| &self.parts[part])
            .filter(|part| part.dimension == *dimension)
            .filter_map(|part| part.value.parse().ok())
            .max()
    }

    pub fn insert(&mut self, path: &Path) -> usize {
        let mut parent = None;
        for end in 1..=path.len() {
            let known = &path[..end];
            let part = self.positions.get(known).copied().unwrap_or_else(|| {
                let (dimension, value) = known[end - 1].clone();
                let part = self.parts.len();
                self.parts.push(Part {
                    extra: self.is_extra(&dimension, &value),
                    regular: false,
                    dimension,
                    value,
                    details: UnitDetails::default(),
                    parent,
                    parts: Vec::new(),
                });
                if let Some(parent) = parent {
                    let parent: &mut Part = &mut self.parts[parent];
                    parent.parts.push(part);
                }
                self.positions.insert(known.to_vec(), part);
                part
            });
            parent = Some(part);
        }
        parent.expect("a part has a path")
    }

    fn is_extra(&self, dimension: &Identifier, value: &str) -> bool {
        self.extras.contains(&(dimension.as_str(), value))
    }

    pub fn dimensions(&self, part: usize) -> Vec<&str> {
        let part = &self.parts[part];
        let mut dimensions = part
            .parent
            .map_or_else(Vec::new, |parent| self.dimensions(parent));
        dimensions.push(part.dimension.as_str());
        dimensions
    }

    pub fn roots(&self) -> Vec<usize> {
        let mut roots = (0..self.parts.len())
            .filter(|&part| self.parts[part].parent.is_none())
            .collect::<Vec<_>>();
        self.sort_parts(&mut roots);
        roots
    }

    pub fn sort(&mut self) {
        for part in 0..self.parts.len() {
            let mut parts = std::mem::take(&mut self.parts[part].parts);
            self.sort_parts(&mut parts);
            self.parts[part].parts = parts;
        }
    }

    fn sort_parts(&self, parts: &mut [usize]) {
        let mut dimensions = Vec::new();
        for &part in parts.iter() {
            if !dimensions.contains(&&self.parts[part].dimension) {
                dimensions.push(&self.parts[part].dimension);
            }
        }
        parts.sort_by_cached_key(|&part| {
            let part = &self.parts[part];
            (
                part.extra,
                dimensions.iter().position(|name| **name == part.dimension),
                part.value.parse::<i64>().unwrap_or(i64::MAX),
                part.value.clone(),
            )
        });
    }
}

pub fn coordinate_name(
    reference: &NativeRef,
    dimension: &str,
    value: &str,
) -> Option<&'static str> {
    native_parts(reference)
        .ok()
        .and_then(|(source, ..)| source.projection.coordinate_name(dimension, value))
}

pub fn coordinate_label(reference: &NativeRef, dimension: &str, value: &str) -> String {
    coordinate_name(reference, dimension, value).map_or_else(
        || format!("{} {value}", capitalized(dimension)),
        str::to_owned,
    )
}

pub fn capitalized(name: &str) -> String {
    let mut text = name.replace('_', " ");
    if let Some(initial) = text.get_mut(..1) {
        initial.make_ascii_uppercase();
    }
    text
}
