use std::{cmp::Reverse, collections::BTreeSet, ops::Range};

use trakkin_mappings_language::Identifier;
use trakkin_mappings_source::projection::Unit;

use crate::align::{
    Outcome,
    evidence::{Evidence, View, median},
};

pub(super) const CLOSE: i64 = 1;

pub(super) struct Ranked<'u> {
    pub confidence: i64,
    pub distance: i64,
    pub close: bool,
    pub rank: usize,
    pub units: &'u [&'u Unit],
    pub windows: Vec<Range<usize>>,
}

#[derive(Eq, PartialEq)]
pub(super) enum Identity<'u> {
    Native(&'u str),
    Placed(Option<&'u str>, Vec<(&'u Identifier, &'u String)>),
}

pub(super) struct Fit {
    pub confidence: i64,
    pub distance: i64,
    pub windows: Vec<Range<usize>>,
    pub close: bool,
}

pub(super) fn choose<'u>(
    mut options: Vec<Ranked<'u>>,
    views: &[Identifier],
) -> Result<Ranked<'u>, Outcome> {
    options
        .sort_unstable_by_key(|option| (Reverse(option.confidence), option.distance, option.rank));
    let mut options = options.into_iter();
    let best = options.next().ok_or(Outcome::Unaligned)?;
    let chosen = selected(best.units, &best.windows, views);
    if options
        .take_while(|option| {
            (option.confidence, option.distance) == (best.confidence, best.distance)
        })
        .any(|option| selected(option.units, &option.windows, views) != chosen)
    {
        return Err(Outcome::Ambiguous);
    }
    Ok(best)
}

pub(super) fn selected<'u>(
    units: &[&'u Unit],
    windows: &[Range<usize>],
    views: &[Identifier],
) -> Vec<Identity<'u>> {
    windows
        .iter()
        .flat_map(|range| &units[range.clone()])
        .map(|unit| match &unit.reference {
            Some(reference) => Identity::Native(reference.as_str()),
            None => Identity::Placed(
                unit.details.date.as_deref(),
                unit.at
                    .iter()
                    .filter(|(name, _)| !views.contains(name))
                    .collect(),
            ),
        })
        .collect()
}

pub(super) fn agreement(run: &Evidence, view: &View<'_>, start: usize) -> i64 {
    (0..run.len())
        .map(|k| {
            let unit = start + k;
            let dated = run.dates[k]
                .zip(view.dates[unit])
                .is_some_and(|(a, b)| (a - b).num_days().abs() <= 1);
            let titled = !run.titles[k].is_disjoint(&view.titles[unit]);
            i64::from(dated) + 2 * i64::from(titled)
        })
        .sum()
}

pub(super) fn align(
    runs: &[Evidence],
    view: &View<'_>,
    packed: bool,
    tolerance: i64,
    require_anchor: bool,
) -> Option<Fit> {
    let units = view.units.len();
    let count = runs.iter().map(Evidence::len).sum::<usize>();
    if count > units || count == 0 {
        return None;
    }
    let mut starts: Option<BTreeSet<usize>> = None;
    let mut anchored = 0;
    let mut distance = 0;
    let mut close = true;
    let mut offset = 0;
    for run in runs {
        if let Some(anchor) = run.anchor {
            let mut closest = ((tolerance + 1, false), BTreeSet::new());
            for start in 0..=units - count {
                let Some(date) = view.dates[start + offset] else {
                    continue;
                };
                let distance = (date - anchor).num_days().abs();
                let single = run.len() == 1;
                let key = (distance, view.extras[start + offset] != single);
                if distance > tolerance || key > closest.0 {
                    continue;
                }
                if key < closest.0 {
                    closest = (key, BTreeSet::new());
                }
                closest.1.insert(start);
            }
            let date = |start: usize| view.dates[start + offset];
            let later = |start: usize| {
                let head = (0..start)
                    .rev()
                    .take_while(|&head| closest.1.contains(&head) && date(head) == date(start))
                    .last();
                head.is_some_and(|head| {
                    (head + offset..view.dates.len())
                        .take_while(|&unit| view.dates[unit] == date(head))
                        .count()
                        <= run.len()
                })
            };
            closest.1 = closest
                .1
                .iter()
                .copied()
                .filter(|&start| !later(start))
                .collect();
            if !closest.1.is_empty() {
                close &= closest.0.0 <= CLOSE;
                distance = distance.max(closest.0.0);
                starts = Some(match starts {
                    Some(previous) => closest.1.intersection(&previous).copied().collect(),
                    None => closest.1,
                });
                anchored += 1;
            } else if view.dates.iter().any(Option::is_some) {
                return None;
            }
        }
        offset += run.len();
    }
    let score = |start: usize| {
        let mut offset = 0;
        runs.iter()
            .map(|run| {
                let total = agreement(run, view, start + offset);
                offset += run.len();
                total
            })
            .sum::<i64>()
    };
    let best = |candidates: &mut dyn Iterator<Item = usize>, minimum: i64| {
        let mut scored = candidates
            .map(|start| (score(start), start))
            .collect::<Vec<_>>();
        scored.sort_unstable_by_key(|&(total, start)| (Reverse(total), start));
        match scored.as_slice() {
            [(total, start), rest @ ..]
                if *total >= minimum && rest.first().is_none_or(|next| next.0 < *total) =>
            {
                Some((*start, *total))
            }
            _ => None,
        }
    };
    let (mut start, agreed) = match starts {
        Some(starts) if starts.len() == 1 => {
            let start = *starts.first()?;
            (start, score(start))
        }
        Some(starts) if !starts.is_empty() => best(&mut starts.into_iter(), 1)?,
        Some(_) => return None,
        None if require_anchor => return None,
        None => {
            close = false;
            match best(&mut (0..=units - count), 3) {
                Some(found) => found,
                None if packed && count == units => (0, 0),
                None => return None,
            }
        }
    };
    let mut windows = Vec::new();
    for run in runs {
        let end = start + run.len();
        let durations = (run.duration, median(view.units[start..end].iter().copied()));
        if let (Some(a), Some(b)) = durations
            && a.max(b) * 5 > a.min(b) * 8
        {
            return None;
        }
        windows.push(start..end);
        start = end;
    }
    Some(Fit {
        confidence: anchored + agreed.min(15),
        distance: if anchored > 0 { distance } else { i64::MAX },
        windows,
        close: close && anchored > 0,
    })
}
