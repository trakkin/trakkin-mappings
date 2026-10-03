use std::ops::Range;

use trakkin_mappings_language::Identifier;
use trakkin_mappings_source::projection::{DimensionRole, Structure, TargetDescriptor};

use super::{
    Levels, Placement, Segment,
    fit::{Fit, align},
    identify::identify,
    segments::fit_segment,
};
use crate::{
    align::{
        Job, Outcome,
        evidence::{Evidence, View},
    },
    catalog::Item,
    statement::window,
};

pub(super) fn place_runs(
    job: &Job,
    descriptor: &TargetDescriptor,
    timeline: &Structure,
    runs: &[Structure],
    evidence: &[Vec<Structure>],
    members: &[&Item],
    levels: &Levels,
) -> Placement {
    let target = &job.target;
    if runs.iter().any(|run| {
        run.units.is_empty()
            || run.units.iter().enumerate().any(|(i, unit)| {
                unit.at
                    .get(target)
                    .and_then(|value| value.parse::<usize>().ok())
                    != Some(i + 1)
            })
    }) {
        return Placement::failed(Outcome::Unnumbered);
    }
    let evidence = runs
        .iter()
        .zip(evidence)
        .zip(members)
        .map(|((run, pooled), member)| {
            let units = run.units.iter().collect::<Vec<_>>();
            let pooled = pooled
                .iter()
                .map(|structure| structure.units.as_slice())
                .collect::<Vec<_>>();
            Evidence::new(&units, &pooled, member.first_date, &member.names)
        })
        .collect::<Vec<_>>();
    let view = View::new(timeline.units.iter().collect(), descriptor);
    let packed = timeline.complete && runs.iter().all(|run| run.complete);
    let place = |members: Range<usize>, packed: bool| {
        align(
            &evidence[members.clone()],
            &view,
            packed,
            job.tolerance,
            job.related,
        )
        .map(|fit| (members, fit))
    };
    let segments = descriptor
        .dimensions
        .iter()
        .filter(|(_, role)| *role == DimensionRole::Segment)
        .map(|(name, _)| name.parse::<Identifier>().expect("segment dimension"))
        .collect::<Vec<_>>();
    let fit = |member: usize| {
        fit_segment(&evidence[member], &view, &segments).map(|range| {
            (
                member..member + 1,
                Fit {
                    confidence: 0,
                    windows: vec![range],
                    close: false,
                },
            )
        })
    };
    let alone = |member: usize| {
        place(member..member + 1, false)
            .map(|placement| (placement, false))
            .or_else(|| {
                (!job.related)
                    .then(|| fit(member))
                    .flatten()
                    .map(|placement| (placement, true))
            })
    };
    let (outcome, placements) = match place(0..runs.len(), packed) {
        Some(placement) => (Outcome::Aligned, vec![placement]),
        None => {
            let (placements, fitted): (Vec<_>, Vec<_>) = (0..runs.len()).filter_map(alone).unzip();
            let outcome = match fitted.first() {
                None => Outcome::Unaligned,
                Some(true) => Outcome::Fitted,
                Some(false) => Outcome::Aligned,
            };
            (outcome, placements)
        }
    };
    let mut segments = Vec::new();
    for (members, fit) in placements {
        for (member, range) in members.zip(&fit.windows) {
            let run = &runs[member];
            let open = !run.complete && range.end == view.units.len() && member + 1 == runs.len();
            let placed = &view.units[range.clone()];
            if let Some(right) = window(&timeline.root, target, placed, open) {
                let units = run.units.iter().collect::<Vec<_>>();
                let identities = if open {
                    Vec::new()
                } else {
                    identify(levels, (run, &units), (timeline, placed))
                };
                segments.push(Segment {
                    left: None,
                    right,
                    units: run.units.len() as u64,
                    open,
                    confidence: fit.confidence,
                    close: fit.close,
                    fitted: outcome == Outcome::Fitted,
                    identities,
                });
            }
        }
    }
    Placement {
        outcome,
        segments,
        unavailable: Vec::new(),
    }
}
