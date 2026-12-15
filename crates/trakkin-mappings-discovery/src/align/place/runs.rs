use std::ops::Range;

use trakkin_mappings_language::Identifier;
use trakkin_mappings_source::projection::{DimensionRole, Structure, TargetDescriptor};

use super::{
    Levels, Placement, Segment,
    fit::{Ranked, align, choose},
    segments::fit_segment,
    spread::{Side, spread},
};
use crate::{
    align::{
        Job, Outcome,
        evidence::{Evidence, view_names, views},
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
    let views = views(timeline, descriptor);
    let names = view_names(descriptor);
    let packed = timeline.complete && runs.iter().all(|run| run.complete);
    let place = |members: Range<usize>, packed: bool| {
        let options = views
            .iter()
            .filter_map(|view| {
                align(
                    &evidence[members.clone()],
                    view,
                    packed,
                    job.tolerance,
                    job.related,
                )
                .map(|fit| Ranked {
                    confidence: fit.confidence,
                    distance: fit.distance,
                    close: fit.close,
                    rank: view.rank,
                    units: &view.units,
                    windows: fit.windows,
                })
            })
            .collect();
        choose(options, &names).map(|ranked| (members, ranked))
    };
    let segments = descriptor
        .dimensions
        .iter()
        .filter(|(_, role)| *role == DimensionRole::Segment)
        .map(|(name, _)| name.parse::<Identifier>().expect("segment dimension"))
        .collect::<Vec<_>>();
    let fit = |member: usize| {
        let options = views
            .iter()
            .filter_map(|view| {
                fit_segment(&evidence[member], view, &segments).map(|range| Ranked {
                    confidence: 0,
                    distance: i64::MAX,
                    close: false,
                    rank: view.rank,
                    units: &view.units,
                    windows: vec![range],
                })
            })
            .collect();
        choose(options, &names)
            .ok()
            .map(|ranked| (member..member + 1, ranked))
    };
    let alone = |member: usize| {
        place(member..member + 1, false)
            .ok()
            .map(|placement| (placement, false))
            .or_else(|| {
                (!job.related)
                    .then(|| fit(member))
                    .flatten()
                    .map(|placement| (placement, true))
            })
    };
    let (outcome, placements) = match place(0..runs.len(), packed) {
        Ok(placement) => (Outcome::Aligned, vec![placement]),
        Err(Outcome::Unaligned) => {
            let (placements, fitted): (Vec<_>, Vec<_>) = (0..runs.len()).filter_map(alone).unzip();
            let outcome = match fitted.first() {
                None => Outcome::Unaligned,
                Some(true) => Outcome::Fitted,
                Some(false) => Outcome::Aligned,
            };
            (outcome, placements)
        }
        Err(outcome) => (outcome, Vec::new()),
    };
    let mut segments = Vec::new();
    for (members, ranked) in placements {
        for (member, range) in members.zip(&ranked.windows) {
            let run = &runs[member];
            let open = !run.complete && range.end == ranked.units.len() && member + 1 == runs.len();
            let placed = &ranked.units[range.clone()];
            if let Some(right) = window(&timeline.root, target, placed, open) {
                let units = run.units.iter().collect::<Vec<_>>();
                let (translations, identities) = spread(
                    levels,
                    Side {
                        structure: run,
                        views: &[],
                        chosen: &units,
                        units: &units,
                    },
                    Side {
                        structure: timeline,
                        views: &views,
                        chosen: ranked.units,
                        units: placed,
                    },
                    open,
                );
                segments.push(Segment {
                    member: Some(member),
                    left: None,
                    right,
                    units: run.units.len() as u64,
                    open,
                    confidence: ranked.confidence,
                    close: ranked.close,
                    fitted: outcome == Outcome::Fitted,
                    translations,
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
