use std::collections::{BTreeSet, HashSet};

use trakkin_mappings_source::projection::{Structure, Unit};

use super::{Identity, Level, Levels, key};
use crate::statement::{quote, window};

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
) -> Vec<Identity> {
    let lefts = things(levels.left.as_ref(), left.0, left.1);
    let rights = things(levels.right.as_ref(), right.0, right.1);
    lefts
        .into_iter()
        .zip(rights)
        .filter(|((_, unit), (_, other))| !(*unit && *other))
        .map(|((left, _), (right, _))| Identity { left, right })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}
