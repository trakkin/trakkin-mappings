use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ops::Range,
};

use crate::{
    catalog::TitleKey,
    lists::{List, Segment, Unit},
};

/// How many shifts the units of one segment may suggest.
const SUGGESTIONS: usize = 7;
const SHIFTS: usize = 64;

/// How much better a new shift has to be before the path changes to it.
const CHANGE: f32 = 2.5;
/// Running on from the end of one segment into the next is hardly a change.
const CONTINUE: f32 = 0.3;

/// How much the same numbers in the segment of the same name are ahead to begin with.
const USUAL: f32 = 2.0;

const SKIPPED: f32 = -0.05;
const ABSENT: f32 = -1.5;
const TITLE: f32 = 3.0;
const DATE: f32 = 1.0;
const COUNTER: f32 = 0.7;
/// Anything lower speaks against a place.
const AGAINST: f32 = -0.5;

/// Two dates of the same release can differ by a day between time zones.
const SAME_RELEASE: i32 = 1;

/// How many days there are between the units of a list that has a new one every week.
const WEEKLY: i32 = 8;

/// Services can list a whole season a week or more apart, which looks like a shift by dates.
const LATE_LISTING: i32 = 21;

/// Where the units of one list are in another.
#[derive(Default)]
pub(crate) struct Placement {
    pub links: Vec<Link>,
    pub titles: Tally,
    pub dates: Tally,
    /// Units that aren't where the rest of the run says they should be.
    pub absent: usize,
    /// How well a run fills the segments it is in.
    pub fit: f32,
    /// How well the first and last date of a run agree with its place.
    pub span: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Link {
    pub left: u32,
    pub right: u32,
    /// How well the two units agree.
    pub agreement: f32,
    /// How much worse the next best place for this part of the list is.
    pub lead: f32,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Tally {
    pub same: usize,
    pub different: usize,
}

/// A segment of the right list, and what to add to a left number to find it there.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Shift {
    segment: usize,
    by: i64,
}

struct Placer<'a> {
    left: Listing<'a>,
    right: Listing<'a>,
    /// The left list is a run that is part of the right one.
    part: bool,
    open: bool,
    common: &'a HashSet<TitleKey>,
    /// The right segment with the same name as each left one.
    homes: Vec<Option<usize>>,
}

struct Listing<'a> {
    segments: &'a [Segment],
    units: Vec<&'a Unit>,
    numbers: Vec<i64>,
    titles: HashMap<TitleKey, usize>,
    /// Where each counter of a segment is, unless several of its units have it.
    counters: HashMap<(usize, i64), Option<usize>>,
    days: HashMap<i32, Vec<usize>>,
}

/// Consecutive left places that share a shift.
struct Piece {
    places: Range<usize>,
    shift: Shift,
    lead: f32,
}

/// Compares the first order of two lists that have units. A run can be anywhere in a list that it
/// is only a part of. Otherwise, the same number in the segment of the same name comes first.
pub(crate) fn place(
    left: &List,
    right: &List,
    part: bool,
    common: &HashSet<TitleKey>,
) -> Placement {
    let (left_segments, right_segments) = (&left.orders[0].segments, &right.orders[0].segments);
    let placer = Placer {
        homes: left_segments
            .iter()
            .map(|segment| {
                right_segments.iter().position(|other| {
                    !part
                        && segment.named_like(other)
                        && (left.coarse.is_some() || begin_alike(left, right))
                })
            })
            .collect(),
        left: Listing::new(left),
        right: Listing::new(right),
        part,
        open: left.open,
        common,
    };
    let mut placement = Placement::default();
    let mut taken = HashMap::<usize, (usize, Link)>::new();
    for segment in placer.left.segments {
        for piece in placer.pieces(segment) {
            for at in piece.places.clone() {
                let Some(other) = placer.target(at, piece.shift) else {
                    placement.absent += usize::from(part);
                    continue;
                };
                placer.tally(at, other, &mut placement);
                let link = Link {
                    left: left.orders[0].places[at].unit,
                    right: right.orders[0].places[other].unit,
                    agreement: placer.agreement(at, piece.shift),
                    lead: piece.lead,
                };
                let best = taken.entry(other).or_insert((at, link));
                if (link.agreement, link.lead) > (best.1.agreement, best.1.lead) {
                    *best = (at, link);
                }
            }
        }
    }
    let mut found = taken
        .into_iter()
        .map(|(other, (at, link))| (at, other, link))
        .collect::<Vec<_>>();
    found.sort_unstable_by_key(|(at, ..)| *at);
    if part {
        let find = |at: usize| {
            let index = found.binary_search_by_key(&at, |(at, ..)| *at).ok()?;
            Some(found[index].1)
        };
        let last = placer.left.units.len() - 1;
        let (first, end) = (find(0), find(last));
        placement.span = first.map_or(0.0, |other| placer.beginning(other))
            + end.map_or(0.0, |other| placer.end(other));
        placement.fit = placer.fit(first, end);
        placement.absent = placement
            .absent
            .max((0..=last).filter(|&at| find(at).is_none()).count());
    }
    placement.links = found.into_iter().map(|(.., link)| link).collect();
    placement
}

/// Whether two runs count from the same unit. If one is longer, that can be a prologue at the
/// start as well as something at the end.
fn begin_alike(left: &List, right: &List) -> bool {
    let same = |a: Option<&Unit>, b: Option<&Unit>| {
        a.zip(b)
            .and_then(|(a, b)| Some((a.day? - b.day?).abs() <= SAME_RELEASE))
            .unwrap_or_default()
    };
    left.open
        || right.open
        || left.units.len() == right.units.len()
        || (same(left.units.first(), right.units.first())
            && !same(left.units.last(), right.units.last()))
}

impl<'a> Listing<'a> {
    fn new(list: &'a List) -> Self {
        let order = &list.orders[0];
        let units = order
            .places
            .iter()
            .map(|place| &list.units[place.unit as usize])
            .collect::<Vec<_>>();
        let segment = |at: usize| order.segments.partition_point(|one| one.places.end <= at);
        let mut titles = HashMap::new();
        let mut counters = HashMap::new();
        let mut days = HashMap::<_, Vec<_>>::new();
        for (at, unit) in units.iter().enumerate() {
            titles.extend(unit.titles.iter().map(|title| (*title, at)));
            if let Some(counter) = unit.counter {
                counters
                    .entry((segment(at), counter))
                    .and_modify(|place| *place = None)
                    .or_insert(Some(at));
            }
            if let Some(day) = unit.day {
                days.entry(day).or_default().push(at);
            }
        }
        Self {
            segments: &order.segments,
            numbers: order.places.iter().map(|place| place.number).collect(),
            units,
            titles,
            counters,
            days,
        }
    }

    fn find(&self, segment: usize, number: i64) -> Option<usize> {
        let places = self.segments[segment].places.clone();
        let found = self.numbers[places.clone()].binary_search(&number).ok()?;
        Some(places.start + found)
    }

    fn segment(&self, at: usize) -> usize {
        self.segments
            .partition_point(|segment| segment.places.end <= at)
    }

    /// Whether a unit and the next one of its segment came out within a week.
    fn weekly(&self, at: usize) -> bool {
        let next = self.units.get(at + 1).and_then(|unit| unit.day);
        let days = self.units[at].day.zip(next);
        self.segment(at) == self.segment(at + 1)
            && days.is_some_and(|(day, next)| (next - day).abs() <= WEEKLY)
    }

    fn titled(&self, unit: &Unit) -> Option<usize> {
        unit.titles
            .iter()
            .find_map(|title| self.titles.get(title).copied())
    }

    fn counted(&self, segment: usize, unit: &Unit) -> Option<usize> {
        let counter = (segment, unit.counter?);
        self.counters.get(&counter).copied().flatten()
    }

    fn released(&self, day: i32) -> &[usize] {
        [day, day - SAME_RELEASE, day + SAME_RELEASE]
            .iter()
            .find_map(|day| self.days.get(day))
            .map_or(&[], Vec::as_slice)
    }
}

impl Placer<'_> {
    fn target(&self, at: usize, shift: Shift) -> Option<usize> {
        self.right
            .find(shift.segment, self.left.numbers[at] + shift.by)
    }

    fn between(&self, at: usize, other: usize) -> Shift {
        Shift {
            segment: self.right.segment(other),
            by: self.right.numbers[other] - self.left.numbers[at],
        }
    }

    /// Splits a segment into pieces that each have one place in the other list.
    fn pieces(&self, segment: &Segment) -> Vec<Piece> {
        let pieces = self.route(segment);
        let home = self.home(segment.places.start);
        let shifted = pieces.iter().any(|piece| Some(piece.shift) != home);
        // A season that is as long in both lists is in the other from its first unit to its last.
        if !shifted
            && let Some(first) = pieces.first()
            && self.whole(segment, first.shift.segment) == home
        {
            let lead = pieces.iter().map(|piece| piece.lead);
            return vec![Piece {
                places: segment.places.clone(),
                shift: first.shift,
                lead: lead.fold(f32::MIN, f32::max),
            }];
        }
        if self.part {
            return pieces;
        }
        pieces
            .into_iter()
            .flat_map(|piece| {
                if segment.extra || self.right.segments[piece.shift.segment].extra {
                    self.supported(piece)
                } else if shifted {
                    self.trimmed(piece, AGAINST).into_iter().collect()
                } else {
                    vec![piece]
                }
            })
            .collect()
    }

    /// Finds the best way through the shifts for one segment.
    fn route(&self, segment: &Segment) -> Vec<Piece> {
        let shifts = self.shifts(segment);
        let places = segment.places.clone();
        if shifts.is_empty() {
            return Vec::new();
        }
        let agreements = places
            .clone()
            .map(|at| {
                shifts
                    .iter()
                    .map(|shift| self.agreement(at, *shift))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let path = self.path(places.start, &shifts, &agreements);
        let mut pieces = Vec::<Piece>::new();
        let mut start = 0;
        for part in path.chunk_by(|a, b| a == b) {
            let range = start..start + part.len();
            start = range.end;
            let Some(chosen) = part[0] else { continue };
            let shift = shifts[chosen];
            let sum = |of: usize| -> f32 {
                range
                    .clone()
                    .filter(|&row| self.target(places.start + row, shift).is_some())
                    .map(|row| agreements[row][of])
                    .sum()
            };
            let rival = (0..shifts.len())
                .filter(|&other| other != chosen)
                .map(sum)
                .fold(0.0, f32::max);
            let usual = self.home(places.start) == Some(shift);
            let mut piece = Piece {
                places: places.start + range.start..places.start + range.end,
                shift,
                lead: sum(chosen) - rival + if usual { USUAL } else { 0.0 },
            };
            if let Some(before) = pieces.last()
                && self.continues(before.places.end, before.shift, shift)
                && piece.lead >= 0.0
            {
                piece.lead = piece.lead.max(before.lead);
            }
            // What follows a shift that holds has moved along with it.
            let kept = pieces.last().is_some_and(|before| {
                let same = before.shift.segment == shift.segment;
                self.prologue(before, &piece)
                    || (same && Some(before.shift) != self.usual(segment, shift.segment))
            });
            if kept {
                pieces.push(piece);
            } else {
                pieces.extend(self.settle(segment, piece));
            }
        }
        pieces
    }

    /// Specials aren't in the same order everywhere, so each one needs evidence of its own or on
    /// both sides.
    fn supported(&self, piece: Piece) -> Vec<Piece> {
        let Some(piece) = self.trimmed(piece, f32::EPSILON) else {
            return Vec::new();
        };
        piece
            .places
            .clone()
            .filter(|&at| self.evidence(at, piece.shift) >= AGAINST)
            .collect::<Vec<_>>()
            .chunk_by(|a, b| a + 1 == *b)
            .map(|run| Piece {
                places: run[0]..run[0] + run.len(),
                ..piece
            })
            .collect()
    }

    /// Starts and ends a piece with units that have enough evidence.
    fn trimmed(&self, piece: Piece, least: f32) -> Option<Piece> {
        let mut places = piece.places.clone();
        let enough = |at: &usize| self.evidence(*at, piece.shift) >= least;
        let first = places.find(enough)?;
        let last = places.rfind(enough).unwrap_or(first);
        Some(Piece {
            places: first..last + 1,
            ..piece
        })
    }

    fn path(&self, start: usize, shifts: &[Shift], agreements: &[Vec<f32>]) -> Vec<Option<usize>> {
        let none = shifts.len();
        let mut scores = vec![0.0_f32; none + 1];
        let mut steps = Vec::with_capacity(agreements.len());
        for (row, agreement) in agreements.iter().enumerate() {
            let best = (0..=none)
                .max_by(|&a, &b| scores[a].total_cmp(&scores[b]).then(b.cmp(&a)))
                .expect("at least one state");
            let mut next = vec![0.0; none + 1];
            let mut from = vec![0; none + 1];
            for state in 0..=none {
                let mut choice = (scores[state], state);
                let changed = (scores[best] - CHANGE, best);
                if changed.0 > choice.0 {
                    choice = changed;
                }
                if state < none && row > 0 {
                    for (before, shift) in shifts.iter().enumerate() {
                        let score = scores[before] - CONTINUE;
                        if score > choice.0 && self.continues(start + row, *shift, shifts[state]) {
                            choice = (score, before);
                        }
                    }
                }
                next[state] = choice.0 + agreement.get(state).copied().unwrap_or(SKIPPED);
                from[state] = choice.1;
            }
            scores = next;
            steps.push(from);
        }
        let mut state = (0..=none)
            .max_by(|&a, &b| scores[a].total_cmp(&scores[b]).then(b.cmp(&a)))
            .expect("at least one state");
        let mut path = vec![None; steps.len()];
        for (row, from) in steps.iter().enumerate().rev() {
            path[row] = (state < none).then_some(state);
            state = from[state];
        }
        path
    }

    /// Whether a list runs from the end of one segment into the start of the next at this place.
    fn continues(&self, at: usize, before: Shift, after: Shift) -> bool {
        after.segment == before.segment + 1
            && at > 0
            && self.target(at - 1, before)
                == Some(self.right.segments[before.segment].places.end - 1)
            && self.target(at, after) == Some(self.right.segments[after.segment].places.start)
    }

    /// Whether the first piece is a prologue listed elsewhere, and the second all of a segment. If
    /// the prologue is an extra from before, a run can also be the first part of one, up to the
    /// same date.
    fn prologue(&self, before: &Piece, piece: &Piece) -> bool {
        let all = &self.right.segments[piece.shift.segment].places;
        let last = piece.places.end - 1;
        let same_day = |at: usize, other: usize| {
            let day = self.left.units[at].day;
            day.is_some_and(|day| self.right.released(day).contains(&other))
        };
        let first_part = self.part
            && self.right.segments[before.shift.segment].extra
            && !same_day(before.places.start, all.start)
            && self
                .target(last, piece.shift)
                .is_some_and(|end| same_day(last, end));
        before.places.end == piece.places.start
            && before.shift.segment != piece.shift.segment
            && self.target(piece.places.start, piece.shift) == Some(all.start)
            && (first_part || piece.places.len() == all.len())
    }

    fn shifts(&self, segment: &Segment) -> Vec<Shift> {
        let mut votes = BTreeMap::<Shift, f32>::new();
        for at in segment.places.clone() {
            let unit = self.left.units[at];
            if let Some(other) = self.right.titled(unit) {
                *votes.entry(self.between(at, other)).or_default() += TITLE;
            }
            let Some(day) = unit.day else { continue };
            let same = &self.left.days[&day];
            let others = self.right.released(day);
            if others.len() == same.len() {
                let turn = same
                    .iter()
                    .position(|&other| other == at)
                    .unwrap_or_default();
                *votes.entry(self.between(at, others[turn])).or_default() += DATE;
            } else if others.len() <= 4 {
                for &other in others {
                    *votes.entry(self.between(at, other)).or_default() += DATE * 0.4;
                }
            }
        }
        let mut suggested = votes.into_iter().collect::<Vec<_>>();
        suggested.sort_by(|a, b| b.1.total_cmp(&a.1));
        suggested.truncate(SUGGESTIONS);
        let mut shifts = suggested
            .into_iter()
            .map(|(shift, _)| shift)
            .collect::<BTreeSet<_>>();
        if self.part {
            shifts.extend(self.beginnings(segment.places.start));
            for shift in shifts.clone() {
                shifts.extend(self.continuations(segment, shift));
            }
        }
        shifts.extend(self.home(segment.places.start));
        shifts.into_iter().take(SHIFTS).collect()
    }

    /// The place in every segment where a run that starts there would be.
    fn beginnings(&self, start: usize) -> impl Iterator<Item = Shift> {
        self.right
            .segments
            .iter()
            .filter(|segment| !segment.extra)
            .map(move |segment| self.between(start, segment.places.start))
    }

    fn continuations(&self, segment: &Segment, mut shift: Shift) -> Vec<Shift> {
        let mut found = Vec::new();
        while let Some(next) = self.right.segments.get(shift.segment + 1) {
            let last = self.right.segments[shift.segment].places.end - 1;
            let number = self.right.numbers[last] - shift.by + 1;
            let Some(at) = segment
                .places
                .clone()
                .find(|&at| self.left.numbers[at] == number)
            else {
                break;
            };
            shift = self.between(at, next.places.start);
            found.push(shift);
        }
        found
    }

    /// The segment of the same name, from its first unit if it has as many.
    fn home(&self, at: usize) -> Option<Shift> {
        let segment = self.homes[self.left.segment(at)]?;
        let own = &self.left.segments[self.left.segment(at)];
        self.whole(own, segment).or(Some(Shift { segment, by: 0 }))
    }

    /// The shift between two segments of the same length.
    fn whole(&self, own: &Segment, segment: usize) -> Option<Shift> {
        let other = &self.right.segments[segment];
        let first = self.between(own.places.start, other.places.start);
        let last = self.between(own.places.end - 1, other.places.end - 1);
        (own.places.len() == other.places.len() && first == last && !other.extra).then_some(first)
    }

    /// Where a segment is in this one if nothing speaks for another place.
    fn usual(&self, segment: &Segment, other: usize) -> Option<Shift> {
        if self.part {
            let other = &self.right.segments[other];
            (!other.extra).then(|| self.between(segment.places.start, other.places.start))
        } else {
            self.home(segment.places.start)
                .filter(|home| home.segment == other)
        }
    }

    /// Doubts a shift within a segment that only dates speak for. If the usual place fits as well,
    /// the units go there or nowhere.
    fn settle(&self, segment: &Segment, mut piece: Piece) -> Option<Piece> {
        let Some(usual) = self
            .usual(segment, piece.shift.segment)
            .filter(|usual| *usual != piece.shift)
        else {
            return Some(piece);
        };
        let placed = piece
            .places
            .clone()
            .filter_map(|at| Some((at, self.target(at, piece.shift)?)))
            .collect::<Vec<_>>();
        let named = |&(at, other): &(usize, usize)| {
            let unit = self.left.units[at];
            let counted = self.right.counted(piece.shift.segment, unit);
            self.right.titled(unit) == Some(other) || counted == Some(other)
        };
        let named = placed.iter().filter(|place| named(place)).count();
        if named >= 2 || named * 5 >= placed.len() {
            return Some(piece);
        }
        if self.whole(segment, piece.shift.segment) == Some(usual) {
            piece.shift = usual;
            return Some(piece);
        }
        let mut gaps = placed
            .iter()
            .filter_map(|&(at, _)| {
                let other = self.target(at, usual)?;
                Some(
                    match (self.left.units[at].day, self.right.units[other].day) {
                        (Some(left), Some(right)) => (left - right).abs(),
                        _ => 0,
                    },
                )
            })
            .collect::<Vec<_>>();
        gaps.sort_unstable();
        let late = gaps.len() * 2 >= placed.len() && gaps[gaps.len() / 2] <= LATE_LISTING;
        (!late).then_some(piece)
    }

    fn agreement(&self, at: usize, shift: Shift) -> f32 {
        let mut score = self.evidence(at, shift);
        let Some(other) = self.target(at, shift) else {
            return score;
        };
        if self.part {
            if at == 0 {
                score += self.beginning(other);
            }
            if at + 1 == self.left.units.len() {
                score += self.end(other) + self.fit(self.target(0, shift), Some(other));
            }
        } else if self.home(at) == Some(shift) {
            let own = self.left.segments[self.left.segment(at)].places.len();
            let size = self.right.segments[shift.segment].places.len();
            score += if own == size { 0.45 } else { 0.15 };
        }
        score
    }

    /// What the titles, dates and counters of two units say.
    fn evidence(&self, at: usize, shift: Shift) -> f32 {
        let Some(other) = self.target(at, shift) else {
            return ABSENT;
        };
        let (left, right) = (self.left.units[at], self.right.units[other]);
        let mut score = 0.0;
        if self.left.counted(self.left.segment(at), left).is_some()
            && let Some(counted) = self.right.counted(shift.segment, left)
        {
            score += if counted == other { COUNTER } else { -COUNTER };
        }
        if let Some(titled) = self.right.titled(left) {
            score += if titled == other { TITLE } else { -TITLE };
        } else if self.left.titled(right).is_some() {
            score -= TITLE;
        }
        if let (Some(a), Some(b)) = (left.day, right.day) {
            // Many units with one date were only listed on that day.
            let elsewhere = self.right.released(a).len() >= self.left.days[&a].len();
            score += if self.right.released(a).contains(&other) {
                DATE
            } else if (a - b).abs() <= SAME_RELEASE {
                DATE * 0.5
            } else if elsewhere {
                -DATE
            } else {
                DATE * -0.25
            };
        }
        score
    }

    fn tally(&self, at: usize, other: usize, placement: &mut Placement) {
        let (left, right) = (self.left.units[at], self.right.units[other]);
        let found = |unit: &Unit, list: &Listing| {
            let titles = unit.titles.iter();
            let telling = titles.filter(|title| !self.common.contains(title));
            telling
                .filter_map(|title| list.titles.get(title))
                .next()
                .copied()
        };
        match found(left, &self.right) {
            Some(titled) if titled == other => placement.titles.same += 1,
            Some(_) => placement.titles.different += 1,
            None if found(right, &self.left).is_some() => placement.titles.different += 1,
            None => {}
        }
        if let (Some(a), Some(b)) = (left.day, right.day) {
            match (a - b).abs() {
                ..=SAME_RELEASE => placement.dates.same += 1,
                4.. => placement.dates.different += 1,
                _ => {}
            }
        }
    }

    fn beginning(&self, other: usize) -> f32 {
        let (Some(a), Some(b)) = (self.left.units[0].day, self.right.units[other].day) else {
            return 0.0;
        };
        match (a - b).abs() {
            ..=SAME_RELEASE => 3.0,
            2..=7 => 1.5,
            8..=45 => 0.0,
            46..=365 => -2.0,
            _ => -5.0,
        }
    }

    fn end(&self, other: usize) -> f32 {
        let last = self.left.units.len() - 1;
        let (Some(a), Some(b)) = (self.left.units[last].day, self.right.units[other].day) else {
            return 0.0;
        };
        if last == 0 {
            return 0.0;
        }
        match (a - b).abs() {
            ..=SAME_RELEASE => 1.0,
            2..=10 => 0.3,
            11..=60 => 0.0,
            _ => -1.5,
        }
    }

    /// A run that fills whole segments is more likely to belong there. One unit always does if the
    /// segment has no more either. But anything that comes out while a segment does has the date of
    /// one of its units.
    fn fit(&self, first: Option<usize>, last: Option<usize>) -> f32 {
        let segment = |at: usize| &self.right.segments[self.right.segment(at)];
        if first.or(last).is_some_and(|at| segment(at).extra) {
            return 0.0;
        }
        let amid = first.is_some_and(|at| at > 0 && self.right.weekly(at - 1))
            && last.is_some_and(|at| self.right.weekly(at));
        if amid {
            return -5.0;
        }
        let starts = first.is_some_and(|at| segment(at).places.start == at);
        let ends = !self.open && last.is_some_and(|at| segment(at).places.end == at + 1);
        if self.left.units.len() == 1 {
            return match (starts, ends) {
                (true, true) => 0.0,
                (true, false) => -1.5,
                (false, true) => -1.0,
                (false, false) => -2.0,
            };
        }
        match (starts, ends) {
            (true, true) => 2.5,
            (true, false) => 0.5,
            (false, true) => 1.0,
            (false, false) => 0.0,
        }
    }
}
