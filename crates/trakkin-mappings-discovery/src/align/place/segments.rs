use std::{collections::BTreeMap, ops::Range};

use trakkin_mappings_language::Identifier;
use trakkin_mappings_source::projection::{
    DimensionRole, Structure, TargetDescriptor, Unit, target_descriptor,
};

use super::{
    Levels, Placement, Segment,
    fit::{Ranked, align, choose},
    spread::{Side, spread},
};
use crate::{
    align::{
        Job, Outcome,
        evidence::{Evidence, View, view_names, views},
    },
    catalog::Catalog,
    statement::window,
};

pub(super) const SEGMENT_DRIFT: i64 = 120;

pub(super) fn place_segments(
    job: &Job,
    descriptor: &TargetDescriptor,
    timeline: &Structure,
    other: &Structure,
    catalog: &Catalog,
    left: usize,
    levels: &Levels,
) -> Placement {
    let row = &catalog.rows[left];
    let Some(left_descriptor) = target_descriptor(&row.reference, &row.kind, job.target.as_str())
    else {
        return Placement::failed(Outcome::Incomparable);
    };
    let own_views = views(other, &left_descriptor);
    let Some(preferred) = own_views.iter().min_by_key(|view| view.rank) else {
        return Placement::failed(Outcome::Unaligned);
    };
    let segment_names = left_descriptor
        .dimensions
        .iter()
        .filter(|(_, role)| *role == DimensionRole::Segment)
        .map(|(name, _)| name.parse::<Identifier>().expect("segment dimension"))
        .collect::<Vec<_>>();
    let mut groups = BTreeMap::<Vec<Option<&String>>, Vec<&Unit>>::new();
    for unit in &preferred.units {
        groups
            .entry(segment_names.iter().map(|name| unit.at.get(name)).collect())
            .or_default()
            .push(unit);
    }
    let views = views(timeline, descriptor);
    let names = view_names(descriptor);
    let default = views
        .iter()
        .min_by_key(|view| view.rank)
        .map_or(&[][..], |view| view.units.as_slice());
    let counterparts = layout(default, descriptor);
    let target = &job.target;
    let translate = |own: &[&Unit], placed: &[&Unit], chosen: &[&Unit]| {
        spread(
            levels,
            Side {
                structure: other,
                views: &own_views,
                chosen: &preferred.units,
                units: own,
            },
            Side {
                structure: timeline,
                views: &views,
                chosen,
                units: placed,
            },
            false,
        )
    };
    let own = layout(&preferred.units, &left_descriptor);
    let agree = !own.is_empty()
        && own.len() == counterparts.len()
        && own
            .iter()
            .zip(&counterparts)
            .all(|((a, x), (b, y))| a == b && x.len() == y.len());
    let mut segments = Vec::new();
    let mut fitted = 0;
    for units in groups.values() {
        let evidence = Evidence::new(units, &[], None, &[]);
        let fit = |segments: &mut Vec<Segment>| {
            let key = segment_values(units[0], &left_descriptor);
            let counterpart = counterparts.get(&key)?;
            let (translations, identities) = translate(units, counterpart, default);
            segments.push(Segment {
                member: None,
                left: Some(window(&other.root, target, units, false)?),
                right: window(&timeline.root, target, counterpart, false)?,
                units: units.len() as u64,
                open: false,
                confidence: 0,
                close: false,
                fitted: true,
                translations,
                identities,
            });
            Some(())
        };
        if evidence.anchor.is_none() {
            if agree && fit(&mut segments).is_some() {
                fitted += 1;
            }
            continue;
        }
        let options = views
            .iter()
            .filter_map(|view| {
                align(
                    std::slice::from_ref(&evidence),
                    view,
                    false,
                    job.tolerance,
                    true,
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
        let Ok(ranked) = choose(options, &names) else {
            if agree && fit(&mut segments).is_some() {
                fitted += 1;
            }
            continue;
        };
        let placed = &ranked.units[ranked.windows[0].clone()];
        let (translations, identities) = translate(units, placed, ranked.units);
        let (Some(left_text), Some(right)) = (
            window(&other.root, target, units, false),
            window(&timeline.root, target, placed, false),
        ) else {
            continue;
        };
        segments.push(Segment {
            member: None,
            left: Some(left_text),
            right,
            units: units.len() as u64,
            open: false,
            confidence: ranked.confidence,
            close: false,
            fitted: false,
            translations,
            identities,
        });
    }
    let outcome = if segments.is_empty() {
        Outcome::Unaligned
    } else if fitted == segments.len() {
        Outcome::Fitted
    } else {
        Outcome::Aligned
    };
    Placement {
        outcome,
        segments,
        unavailable: Vec::new(),
    }
}

pub(super) fn segment_values(unit: &Unit, descriptor: &TargetDescriptor) -> Vec<String> {
    descriptor
        .dimensions
        .iter()
        .filter(|(_, role)| *role == DimensionRole::Segment)
        .filter_map(|(name, _)| {
            let name = name.parse::<Identifier>().ok()?;
            unit.at.get(&name).cloned()
        })
        .collect()
}

pub(super) fn layout<'u>(
    units: &[&'u Unit],
    descriptor: &TargetDescriptor,
) -> BTreeMap<Vec<String>, Vec<&'u Unit>> {
    let mut layout = BTreeMap::<Vec<String>, Vec<&Unit>>::new();
    for unit in units.iter().filter(|unit| !descriptor.extra(&unit.at)) {
        layout
            .entry(segment_values(unit, descriptor))
            .or_default()
            .push(unit);
    }
    layout
}

pub(super) fn fit_segment(
    run: &Evidence,
    view: &View<'_>,
    segments: &[Identifier],
) -> Option<Range<usize>> {
    let segment = |index: usize| {
        segments
            .iter()
            .map(|name| view.units[index].at.get(name))
            .collect::<Vec<_>>()
    };
    let mut fits = Vec::new();
    let mut start = 0;
    while start < view.units.len() {
        let mut end = start + 1;
        while end < view.units.len() && segment(end) == segment(start) {
            end += 1;
        }
        if !view.extras[start] && end - start == run.len() {
            fits.push(start..end);
        }
        start = end;
    }
    let distance = |range: &Range<usize>| {
        run.anchor
            .zip(view.dates[range.start])
            .map(|(anchor, date)| (date - anchor).num_days().abs())
    };
    match run.anchor {
        Some(_) => {
            let mut near = fits
                .into_iter()
                .filter_map(|range| distance(&range).map(|days| (days, range)))
                .filter(|(days, _)| *days <= SEGMENT_DRIFT)
                .collect::<Vec<_>>();
            near.sort_by_key(|(days, range)| (*days, range.start));
            match near.as_slice() {
                [(days, range), rest @ ..] if rest.first().is_none_or(|next| next.0 > *days) => {
                    Some(range.clone())
                }
                _ => None,
            }
        }
        None => match fits.as_slice() {
            [range] => Some(range.clone()),
            _ => None,
        },
    }
}
