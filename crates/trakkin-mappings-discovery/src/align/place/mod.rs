mod fit;
mod runs;
mod segments;
mod spread;

use serde::{Deserialize, Serialize};
use trakkin_mappings_language::{Identifier, NativeRef};
use trakkin_mappings_source::projection::{
    Checker, Structure, TargetDescriptor, Unit, target_descriptor,
};

use self::{runs::place_runs, segments::place_segments};
use super::{Job, Outcome, Work};
use crate::catalog::{Catalog, Item};

#[derive(Deserialize, Serialize)]
pub(super) struct Segment {
    pub(super) member: Option<usize>,
    pub(super) left: Option<String>,
    pub(super) right: String,
    pub(super) units: u64,
    pub(super) open: bool,
    pub(super) confidence: i64,
    pub(super) close: bool,
    pub(super) fitted: bool,
    pub(super) translations: Vec<Translation>,
    pub(super) identities: Vec<Translation>,
}

#[derive(Default)]
pub(super) struct Levels {
    pub(super) left: Option<Level>,
    pub(super) right: Option<Level>,
}

pub(super) struct Level {
    pub(super) descriptor: TargetDescriptor,
    pub(super) coarse: Vec<Structure>,
}

#[derive(Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
pub(super) struct Translation {
    pub(super) left: String,
    pub(super) right: String,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Placement {
    pub(super) outcome: Outcome,
    pub(super) segments: Vec<Segment>,
    pub(super) unavailable: Vec<NativeRef>,
}

impl Placement {
    fn failed(outcome: Outcome) -> Self {
        Self {
            outcome,
            segments: Vec::new(),
            unavailable: Vec::new(),
        }
    }

    pub(super) fn changed(unavailable: Vec<NativeRef>) -> Self {
        Self {
            unavailable,
            ..Self::failed(Outcome::Unavailable)
        }
    }
}

pub(super) fn place(checker: &mut Checker<'_, '_>, catalog: &Catalog, job: &Job) -> Placement {
    let container = &catalog.rows[job.container];
    let target = &job.target;
    let Some(descriptor) =
        target_descriptor(&container.reference, &container.kind, target.as_str())
    else {
        return Placement::failed(Outcome::Incomparable);
    };
    let mut unavailable = Vec::new();
    let mut load = |checker: &mut Checker<'_, '_>, index: usize| {
        let root = &catalog.rows[index].reference;
        checker
            .structure(root, target)
            .inspect_err(|_| unavailable.push(root.clone()))
            .ok()
    };
    let (Some(timeline), Some(own)) = (load(checker, job.container), load(checker, job.head()))
    else {
        return Placement {
            unavailable,
            ..Placement::failed(Outcome::Unavailable)
        };
    };
    let pooled = match &job.work {
        Work::Run { pooled, .. } => pooled
            .iter()
            .filter_map(|&index| load(checker, index))
            .collect(),
        Work::Segments { .. } => Vec::new(),
    };
    let levels = Levels {
        left: level(checker, &catalog.rows[job.head()], target),
        right: level(checker, container, target),
    };
    let mut placement = match &job.work {
        Work::Run { run, .. } => place_runs(
            job,
            &descriptor,
            &timeline,
            std::slice::from_ref(&own),
            &[pooled],
            &[&catalog.rows[*run]],
            &levels,
        ),
        Work::Segments { left } => {
            place_segments(job, &descriptor, &timeline, &own, catalog, *left, &levels)
        }
    };
    if placement.outcome == Outcome::Unaligned && !timeline.complete {
        unavailable.push(container.reference.clone());
    }
    placement.unavailable = unavailable;
    placement
}

fn level(checker: &mut Checker<'_, '_>, row: &Item, target: &Identifier) -> Option<Level> {
    let descriptor = target_descriptor(&row.reference, &row.kind, target.as_str())?;
    let coarse = super::coarser(row, target)
        .iter()
        .filter_map(|coarse| checker.structure(&row.reference, coarse).ok())
        .collect();
    Some(Level { descriptor, coarse })
}

fn key(unit: &Unit) -> String {
    unit.reference.as_ref().map_or_else(
        || format!("{:?}", unit.at),
        |reference| reference.as_str().to_owned(),
    )
}

#[cfg(test)]
mod tests;
