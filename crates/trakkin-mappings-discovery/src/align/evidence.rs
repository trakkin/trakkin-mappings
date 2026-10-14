use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::NaiveDate;
use trakkin_mappings_language::Identifier;
use trakkin_mappings_source::projection::{
    DimensionRole, Structure, TargetDescriptor, Unit, matching_title,
};

const DISTINCTIVE: usize = 4;

pub(super) struct Evidence {
    pub anchor: Option<NaiveDate>,
    pub dates: Vec<Option<NaiveDate>>,
    pub titles: Vec<BTreeSet<String>>,
    pub duration: Option<u64>,
}

pub(super) struct View<'u> {
    pub units: Vec<&'u Unit>,
    pub dates: Vec<Option<NaiveDate>>,
    pub titles: Vec<BTreeSet<String>>,
    pub extras: Vec<bool>,
    pub rank: usize,
}

impl Evidence {
    pub fn new(
        units: &[&Unit],
        pooled: &[&[Unit]],
        anchor: Option<NaiveDate>,
        names: &[Box<str>],
    ) -> Self {
        let dates = (0..units.len())
            .map(|i| {
                std::iter::once(units[i])
                    .chain(pooled.iter().filter_map(|other| other.get(i)))
                    .find_map(|unit| unit.details.date.as_deref().and_then(date))
            })
            .collect::<Vec<_>>();
        let titles = (0..units.len())
            .map(|i| {
                std::iter::once(units[i])
                    .chain(pooled.iter().filter_map(|other| other.get(i)))
                    .flat_map(|unit| {
                        unit.details
                            .titles
                            .iter()
                            .map(|title| matching_title(title))
                    })
                    .chain(
                        (units.len() == 1)
                            .then_some(names)
                            .into_iter()
                            .flatten()
                            .map(|name| name.to_string()),
                    )
                    .collect()
            })
            .collect();
        let titles = distinctive(titles);
        Self {
            anchor: dates.first().copied().flatten().or(anchor),
            dates,
            titles,
            duration: median(units.iter().copied()),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.dates.len()
    }
}

impl<'u> View<'u> {
    pub fn new(units: Vec<&'u Unit>, descriptor: &TargetDescriptor, rank: usize) -> Self {
        let titles = units
            .iter()
            .map(|unit| {
                unit.details
                    .titles
                    .iter()
                    .map(|title| matching_title(title))
                    .collect()
            })
            .collect();
        Self {
            dates: units
                .iter()
                .map(|unit| unit.details.date.as_deref().and_then(date))
                .collect(),
            titles: distinctive(titles),
            extras: units
                .iter()
                .map(|unit| descriptor.extra(&unit.at))
                .collect(),
            units,
            rank,
        }
    }
}

fn pattern(title: &str) -> String {
    title
        .chars()
        .filter(|c| !c.is_numeric() && !c.is_whitespace())
        .collect()
}

fn distinctive(titles: Vec<BTreeSet<String>>) -> Vec<BTreeSet<String>> {
    let mut patterns = HashMap::<String, usize>::new();
    for title in titles.iter().flatten() {
        *patterns.entry(pattern(title)).or_default() += 1;
    }
    titles
        .into_iter()
        .map(|set| {
            set.into_iter()
                .filter(|title| {
                    let pattern = pattern(title);
                    pattern.chars().count() >= DISTINCTIVE && patterns[&pattern] == 1
                })
                .collect()
        })
        .collect()
}

pub(super) fn views<'u>(timeline: &'u Structure, descriptor: &TargetDescriptor) -> Vec<View<'u>> {
    let names = descriptor
        .dimensions
        .iter()
        .filter(|(_, role)| *role == DimensionRole::View)
        .map(|(name, _)| name.parse::<Identifier>().expect("view dimension"))
        .collect::<Vec<_>>();
    let mut grouped = BTreeMap::<Vec<Option<&String>>, Vec<&Unit>>::new();
    for unit in &timeline.units {
        grouped
            .entry(names.iter().map(|name| unit.at.get(name)).collect())
            .or_default()
            .push(unit);
    }
    grouped
        .into_iter()
        .map(|(view, units)| {
            let rank = view
                .iter()
                .flatten()
                .map(|value| descriptor.view_rank(value))
                .min()
                .unwrap_or_default();
            View::new(units, descriptor, rank)
        })
        .collect()
}

pub(super) fn view_names(descriptor: &TargetDescriptor) -> Vec<Identifier> {
    descriptor
        .dimensions
        .iter()
        .filter(|(_, role)| *role == DimensionRole::View)
        .map(|(name, _)| name.parse().expect("view dimension"))
        .collect()
}

pub(super) fn median<'u>(units: impl Iterator<Item = &'u Unit>) -> Option<u64> {
    let mut durations = units
        .filter_map(|unit| unit.details.duration_seconds)
        .collect::<Vec<_>>();
    durations.sort_unstable();
    durations.get(durations.len() / 2).copied()
}

pub(super) fn date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.get(..10)?, "%Y-%m-%d").ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_placeholder_titles_are_not_evidence_in_any_language() {
        use trakkin_mappings_source::projection::{TargetDescriptor, Unit, UnitDetails};
        let unit = |episode: usize, titles: &[&str]| Unit {
            at: [("episode".parse().unwrap(), episode.to_string())].into(),
            reference: None,
            native_id: None,
            details: UnitDetails {
                titles: titles.iter().map(|title| (*title).into()).collect(),
                date: None,
                duration_seconds: None,
            },
        };
        let timeline = [
            unit(1, &["Episode 1", "第1話", "The Beginning"]),
            unit(2, &["Episode 2", "第2話", "Ova"]),
            unit(3, &["Episode 3", "第3話", "The Beginning"]),
        ];
        let descriptor = TargetDescriptor {
            dimensions: &[],
            comparable: true,
            views: &[],
            extras: &[],
        };
        let view = View::new(timeline.iter().collect(), &descriptor, 0);
        assert!(view.titles.iter().all(|titles| titles.is_empty()));
        let timeline = [
            unit(1, &["Episode 1", "Runaway Kuro"]),
            unit(2, &["Episode 2"]),
        ];
        let view = View::new(timeline.iter().collect(), &descriptor, 0);
        assert_eq!(
            view.titles
                .iter()
                .map(|titles| titles.iter().cloned().collect::<Vec<_>>())
                .collect::<Vec<_>>(),
            [vec!["runaway kuro".to_owned()], vec![]]
        );
    }
}
