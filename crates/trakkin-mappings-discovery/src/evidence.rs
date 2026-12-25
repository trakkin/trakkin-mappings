use chrono::{Datelike, NaiveDate};
use trakkin_mappings_source::projection::{RelationKind, TitleKind};

use crate::{
    catalog::{Entry, Name},
    lists::List,
    place::Placement,
};

/// The least that two entries need to count as the same.
const ENOUGH: f32 = 6.0;
const ENOUGH_FOR_ONE_UNIT: f32 = 4.5;

/// One ID is often wrong. Two that agree hardly ever are.
const ONE_IDENTIFIER: f32 = 4.0;
const NEUTRAL_IDENTIFIER: f32 = 5.5;
pub(crate) const TWO_IDENTIFIERS: f32 = 6.0;

const SAME_WEEK: f32 = 1.5;

/// Services often list the same work with other dates.
const OTHER_DATES: f32 = -1.0;

/// How much a second name in common adds to the first.
pub(crate) const SECOND_NAME: f32 = 1.0;

/// How much better the best answer has to be than the next one.
pub(crate) const LEAD: f32 = 2.0;

/// With this much, people are asked.
pub(crate) const WORTH_ASKING: f32 = 4.0;

/// What speaks for two entries belonging together, by independent kinds. Negative values speak
/// against it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Evidence {
    pub identifier: f32,
    pub name: f32,
    pub relation: f32,
    pub tags: f32,
    pub dates: f32,
    pub titles: f32,
    pub size: f32,
}

impl Evidence {
    /// Services find each other's IDs by name. That both have the same one of a third service says
    /// more.
    pub fn one_identifier(neutral: bool) -> f32 {
        if neutral {
            NEUTRAL_IDENTIFIER
        } else {
            ONE_IDENTIFIER
        }
    }

    /// A person who maps two entries is as good as two IDs.
    pub fn contributed() -> Self {
        Self {
            identifier: TWO_IDENTIFIERS,
            ..Self::default()
        }
    }

    pub fn same_name(one: &Name, other: &Name) -> f32 {
        let native = [one, other]
            .iter()
            .filter(|name| name.kind == TitleKind::Native)
            .count();
        [2.5, 3.0, 4.0][native]
    }

    /// What a name says less when unrelated works share it by chance.
    pub fn chance(name: &Name, rare: bool) -> f32 {
        if !rare {
            1.5
        } else if name.short {
            1.0
        } else {
            0.0
        }
    }

    pub fn part_of_name(letters: usize) -> f32 {
        1.2 + (letters as f32 / 20.0).min(1.0)
    }

    pub fn related(kind: RelationKind) -> f32 {
        match kind {
            RelationKind::Sequel | RelationKind::Prequel => 2.0,
            _ => 1.5,
        }
    }

    /// Two names of one work can differ, for example because one is a translation. That only casts
    /// doubt on a single ID.
    pub fn different_names(&mut self) {
        if self.name <= 0.0 && self.identifier < TWO_IDENTIFIERS {
            self.name = -1.0;
        }
    }

    /// A third service has the two as different works, which leaves nothing of a single ID.
    pub fn different_identifiers(&mut self) {
        if self.identifier < TWO_IDENTIFIERS {
            self.identifier = if self.identifier > 0.0 { 0.0 } else { -1.0 };
        }
    }

    /// Adds what the entries say about when they came out.
    pub fn first_dates(&mut self, one: &Entry, other: &Entry) {
        let (Some(a), Some(b)) = (one.first, other.first) else {
            return;
        };
        self.dates += if year_only(a) || year_only(b) {
            if (a - b).abs() < 366 { 0.5 } else { -1.0 }
        } else {
            match (a - b).abs() {
                ..=1 => 3.0,
                2..=7 => SAME_WEEK,
                8..=45 => 0.5,
                46..=400 => 0.0,
                _ if self.identifier >= TWO_IDENTIFIERS => -1.0,
                _ => -2.0,
            }
        };
    }

    /// Compares how long two lists are, season by season, and how much of them is the same. One
    /// that isn't over yet says nothing.
    pub fn sizes(one: &List, other: &List, linked: usize) -> f32 {
        let [ours, theirs] = [one, other].map(|list| {
            let segments = list.orders[0].segments.iter();
            segments
                .filter(|segment| !segment.extra)
                .map(|segment| segment.places.len())
                .collect::<Vec<_>>()
        });
        let [a, b] = [&ours, &theirs].map(|sizes| sizes.iter().sum::<usize>());
        if one.open || other.open {
            0.0
        } else if ours == theirs {
            (0.25 + 0.05 * a as f32).min(2.5)
        } else if one.coarse.is_some() && a.min(b) <= 1 {
            // Many series are listed with only their first unit.
            0.0
        } else if one.coarse.is_some() {
            if linked * 2 < a.min(b) { -2.5 } else { 0.0 }
        } else if a.min(b) * 5 >= a.max(b) * 4 {
            0.0
        } else {
            -1.5
        }
    }

    /// Adds what the units of two lists say.
    pub fn units(&mut self, placement: &Placement) {
        let net = |same: usize, different: usize| same as f32 - different as f32;
        let (titles, dates) = (placement.titles, placement.dates);
        self.titles = (2.0 * net(titles.same, titles.different)).clamp(-10.0, 10.0);
        let units = (0.5 * net(dates.same, dates.different)).clamp(-5.0, 4.0) + placement.span;
        self.size = placement.fit;
        if placement.absent > 0 {
            self.size -= 1.5 + (0.5 * placement.absent as f32).min(5.0);
        }
        self.dates = if self.dates >= SAME_WEEK {
            // Many services only have the first date right.
            if self.name > 0.0 || self.identifier >= TWO_IDENTIFIERS {
                self.size = self.size.max(0.0);
            }
            self.dates + units.max(0.0)
        } else if self.dates.min(units) < 0.0 && self.dates.max(units) <= 0.0 {
            // Both say the same thing.
            self.dates.min(units)
        } else {
            self.dates + units
        };
        if self.identifier >= TWO_IDENTIFIERS {
            self.dates = self.dates.max(0.0);
        } else if self.identifier >= ONE_IDENTIFIER && self.name > 0.0 {
            self.dates = self.dates.max(OTHER_DATES);
        }
    }

    pub fn total(&self) -> f32 {
        self.identifier
            + self.name
            + self.relation
            + self.tags
            + self.dates
            + self.titles
            + self.size
    }

    pub fn enough(&self, one_unit: bool) -> bool {
        let least = if one_unit {
            ENOUGH_FOR_ONE_UNIT
        } else {
            ENOUGH
        };
        let independent = self.identifier >= NEUTRAL_IDENTIFIER || self.kinds().count() >= 2;
        self.total() >= least && independent
    }

    /// How sure the total makes it that two entries belong together, in percent.
    pub fn confidence(&self) -> u8 {
        (100.0 / (1.0 + (0.75 * (WORTH_ASKING - self.total())).exp())) as u8
    }

    pub fn kinds(&self) -> impl Iterator<Item = &'static str> {
        [
            ("identifier", self.identifier),
            ("name", self.name),
            ("tags", self.tags),
            ("relation", self.relation),
            ("dates", self.dates),
            ("titles", self.titles),
            ("size", self.size),
        ]
        .into_iter()
        .filter_map(|(kind, value)| (value >= 0.5).then_some(kind))
    }
}

/// Services write a date they only know the year of as its first day.
fn year_only(day: i32) -> bool {
    NaiveDate::from_num_days_from_ce_opt(day).is_some_and(|date| date.ordinal() == 1)
}
