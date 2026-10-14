use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ops::Range,
};

use trakkin_mappings_source::projection::{Structure, Unit};

use super::{Level, Levels, Translation, key};
use crate::{
    align::evidence::View,
    statement::{quote, window},
};

pub(super) struct Side<'s, 'u> {
    pub(super) structure: &'s Structure,
    pub(super) views: &'s [View<'u>],
    pub(super) chosen: &'s [&'u Unit],
    pub(super) units: &'s [&'u Unit],
}

pub(super) fn things(
    level: Option<&Level>,
    structure: &Structure,
    mapped: &[&Unit],
) -> Vec<(String, bool)> {
    let (Some(level), Some(first)) = (level, mapped.first()) else {
        return Vec::new();
    };
    if !structure.complete {
        return Vec::new();
    }
    let placed = mapped.iter().map(|unit| key(unit)).collect::<HashSet<_>>();
    let covers = |units: Vec<&Unit>| {
        let regular = units
            .iter()
            .filter(|unit| !level.descriptor.extra(&unit.at))
            .collect::<Vec<_>>();
        let relevant = if regular.is_empty() {
            units.iter().collect()
        } else {
            regular
        };
        let within = units.iter().map(|unit| key(unit)).collect::<HashSet<_>>();
        !units.is_empty()
            && placed.is_subset(&within)
            && relevant.iter().all(|unit| placed.contains(&key(unit)))
    };
    let mut found = Vec::new();
    if covers(structure.units.iter().collect()) {
        found.push((0, quote(structure.root.as_str()), false));
    }
    for coarse in level.coarse.iter().filter(|coarse| coarse.complete) {
        let Some(unit) = coarse.units.iter().find(|unit| {
            unit.at
                .iter()
                .all(|(name, value)| first.at.get(name) == Some(value))
        }) else {
            continue;
        };
        if level.descriptor.extra(&unit.at) {
            continue;
        }
        let within = structure
            .units
            .iter()
            .filter(|member| {
                unit.at
                    .iter()
                    .all(|(name, value)| member.at.get(name) == Some(value))
            })
            .collect();
        if covers(within)
            && let Some(text) = window(&coarse.root, &coarse.target, &[unit], false)
        {
            found.push((unit.at.len(), text, false));
        }
    }
    if let [unit] = mapped
        && unit.reference.is_some()
        && let Some(text) = window(&structure.root, &structure.target, mapped, false)
    {
        found.push((usize::MAX, text, true));
    }
    found.sort_by_key(|(depth, ..)| *depth);
    found
        .into_iter()
        .map(|(_, text, unit)| (text, unit))
        .collect()
}

pub(super) fn identify(
    levels: &Levels,
    left: (&Structure, &[&Unit]),
    right: (&Structure, &[&Unit]),
    found: &mut BTreeSet<Translation>,
) {
    let lefts = things(levels.left.as_ref(), left.0, left.1);
    let rights = things(levels.right.as_ref(), right.0, right.1);
    for ((left, unit), (right, other)) in lefts.into_iter().zip(rights) {
        if !(unit && other) {
            found.insert(Translation { left, right });
        }
    }
}

pub(super) fn spread(
    levels: &Levels,
    left: Side<'_, '_>,
    right: Side<'_, '_>,
    open: bool,
) -> (Vec<Translation>, Vec<Translation>) {
    let mut translations = Vec::new();
    let mut identities = BTreeSet::new();
    let mut relate = |own: &[&Unit], other: &[&Unit], open: bool, translated: bool| {
        if !open {
            identify(
                levels,
                (left.structure, own),
                (right.structure, other),
                &mut identities,
            );
        }
        if translated
            && let (Some(left), Some(right)) = (
                window(&left.structure.root, &left.structure.target, own, open),
                window(&right.structure.root, &right.structure.target, other, open),
            )
        {
            translations.push(Translation { left, right });
        }
    };
    relate(left.units, right.units, open, false);
    for (side, mirrored) in [(&right, false), (&left, true)] {
        for view in side
            .views
            .iter()
            .filter(|view| !std::ptr::eq(view.units.as_slice(), side.chosen))
        {
            let pieces = pieces(side.units, view);
            let whole = pieces.len() == 1;
            for (mine, theirs) in pieces {
                let open = open
                    && whole
                    && mine == (0..side.units.len())
                    && theirs.end == view.units.len();
                let moved = &view.units[theirs];
                if mirrored {
                    relate(moved, &right.units[mine], open, true);
                } else {
                    relate(&left.units[mine], moved, open, true);
                }
            }
        }
    }
    (translations, identities.into_iter().collect())
}

pub(super) fn pieces(placed: &[&Unit], view: &View<'_>) -> Vec<(Range<usize>, Range<usize>)> {
    let mut shared = HashMap::<&_, usize>::new();
    for unit in &view.units {
        *shared.entry(&unit.at).or_default() += 1;
    }
    let positions = view
        .units
        .iter()
        .enumerate()
        .filter(|(_, unit)| shared[&unit.at] == 1)
        .filter_map(|(index, unit)| Some((unit.reference.as_ref()?.as_str(), index)))
        .collect::<HashMap<_, _>>();
    let mut pieces = Vec::<(Range<usize>, Range<usize>)>::new();
    for (index, unit) in placed.iter().enumerate() {
        let Some(&position) = unit
            .reference
            .as_ref()
            .and_then(|reference| positions.get(reference.as_str()))
        else {
            continue;
        };
        match pieces.last_mut() {
            Some((mine, theirs)) if mine.end == index && theirs.end == position => {
                mine.end += 1;
                theirs.end += 1;
            }
            _ => pieces.push((index..index + 1, position..position + 1)),
        }
    }
    pieces
}
