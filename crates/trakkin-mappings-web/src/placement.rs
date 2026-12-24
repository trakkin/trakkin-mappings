use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    iter,
};

use serde::Serialize;
use trakkin_mappings_index::{Connection, Span};
use trakkin_mappings_language::{Digest, Fragment, NativeRef};
use trakkin_mappings_source::projection::{Outline, UnitDetails};

use crate::places::{Entries, Place, Stretch, Values};

const MOST_ADDED_PARTS: usize = 2000;

/// Connects `count` parts, one by one, to consecutive positions. A single part can lead to several
/// places, and without any it leads to the entry itself.
#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct PartConnection {
    first: usize,
    count: usize,
    #[schema(value_type = String)]
    to: NativeRef,
    #[schema(value_type = Option<String>, required = true)]
    via: Option<NativeRef>,
    #[schema(value_type = Vec<String>)]
    mappings: Vec<Digest>,
    places: Vec<Place>,
    #[schema(required = true)]
    title: Option<String>,
    #[schema(required = true)]
    date: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct EntryConnection {
    #[schema(value_type = String)]
    to: NativeRef,
    #[schema(value_type = Option<String>, required = true)]
    via: Option<NativeRef>,
    #[schema(value_type = Vec<String>)]
    mappings: Vec<Digest>,
    here: Vec<Place>,
    there: Vec<Place>,
}

struct Candidate<'a> {
    to: &'a NativeRef,
    via: Option<&'a NativeRef>,
    mappings: Vec<&'a Digest>,
    rank: usize,
    here: Vec<Place>,
    there: Vec<Place>,
    details: Option<UnitDetails>,
}

pub(crate) struct Placement<'a> {
    pub outline: Outline,
    entries: &'a Entries,
    compared: &'a BTreeMap<NativeRef, Outline>,
    parts: BTreeMap<usize, Vec<Candidate<'a>>>,
    itself: Vec<Candidate<'a>>,
    elsewhere: Vec<Candidate<'a>>,
}

impl<'a> Placement<'a> {
    pub fn new(
        outline: Outline,
        entries: &'a Entries,
        compared: &'a BTreeMap<NativeRef, Outline>,
    ) -> Self {
        Self {
            outline,
            entries,
            compared,
            parts: BTreeMap::new(),
            itself: Vec::new(),
            elsewhere: Vec::new(),
        }
    }

    pub fn place(&mut self, connection: &'a Connection) {
        match &connection.span {
            Span::Positional(fragment) => self.place_fragment(connection, fragment),
            Span::Collective { here, there } => {
                let there = there
                    .iter()
                    .filter_map(|interval| Place::new(interval, self.entries))
                    .collect::<Vec<_>>();
                for interval in here {
                    let candidate = || Candidate::new(connection, 0, there.clone());
                    match Stretch::new(interval) {
                        Some(stretch) => {
                            self.place_stretch(&stretch, connection.via.is_none(), |_| candidate());
                        }
                        None => self.itself.push(candidate()),
                    }
                }
            }
        }
    }

    fn place_fragment(&mut self, connection: &'a Connection, fragment: &Fragment) {
        let (entries, compared) = (self.entries, self.compared);
        let there = Stretch::new(&fragment.target);
        let rank = there.as_ref().map_or(0, |there| there.rank);
        let candidate = |values: Option<Values>| {
            let place = there
                .as_ref()
                .zip(values)
                .map(|(there, values)| there.place(&values, entries));
            Candidate::new(connection, rank, place.into_iter().collect())
        };
        let Some(here) = Stretch::new(&fragment.origin) else {
            let values = there.as_ref().map(|there| there.values.clone());
            return self.itself.push(candidate(values));
        };
        self.place_stretch(&here, connection.via.is_none(), |values| {
            let reached = there
                .as_ref()
                .and_then(|there| there.reached(values, fragment));
            let details = there
                .as_ref()
                .zip(reached.as_ref())
                .and_then(|(there, at)| {
                    let outline = compared.get(there.reference)?;
                    let part = outline.find(&there.path(&at.first()))?;
                    Some(outline.parts[part].details.clone())
                });
            Candidate {
                details,
                ..candidate(reached)
            }
        });
    }

    fn place_stretch(
        &mut self,
        here: &Stretch<'_>,
        direct: bool,
        candidate: impl Fn(&Values) -> Candidate<'a>,
    ) {
        if !here.view.is_empty() && here.view != self.outline.view {
            if direct {
                self.elsewhere.push(Candidate {
                    here: vec![here.place(&here.values, self.entries)],
                    ..candidate(&here.values)
                });
            }
            return;
        }
        for values in here.each(&here.values, &self.outline) {
            let path = here.path(&values.first());
            let part = match self.outline.find(&path) {
                Some(part) => part,
                None if direct && self.outline.parts.len() < MOST_ADDED_PARTS => {
                    self.outline.insert(&path)
                }
                None => continue,
            };
            self.parts.entry(part).or_default().push(candidate(&values));
        }
    }

    /// Whether a part or one around it is connected to such an entry.
    pub fn leads(&self, part: usize, to: impl Fn(&NativeRef) -> bool) -> bool {
        iter::successors(Some(part), |&part| self.outline.parts[part].parent)
            .filter_map(|part| self.parts.get(&part))
            .flatten()
            .any(|candidate| to(candidate.to))
    }

    pub fn connections(
        self,
        order: &[usize],
        comparing: bool,
    ) -> (Vec<PartConnection>, Vec<EntryConnection>) {
        let outline = &self.outline;
        let chosen = self
            .parts
            .into_iter()
            .map(|(part, candidates)| (part, choose(candidates)))
            .collect::<BTreeMap<_, _>>();
        let mut inside = BTreeMap::<usize, BTreeSet<&NativeRef>>::new();
        for (&part, candidates) in &chosen {
            let mut above = outline.parts[part].parent;
            while let Some(parent) = above {
                let found = inside.entry(parent).or_default();
                found.extend(candidates.iter().map(|candidate| candidate.to));
                above = outline.parts[parent].parent;
            }
        }
        let linked = chosen
            .values()
            .flatten()
            .map(|candidate| (candidate.to, candidate.via.is_none()))
            .collect::<BTreeSet<_>>();

        let mut part_connections = Vec::<PartConnection>::new();
        let mut latest = HashMap::new();
        for (position, part) in order.iter().enumerate() {
            for candidate in chosen.get(part).into_iter().flatten() {
                if inside
                    .get(part)
                    .is_some_and(|found| found.contains(candidate.to))
                {
                    continue;
                }
                let run = latest
                    .get(candidate.to)
                    .map(|&run: &usize| &mut part_connections[run])
                    .filter(|run| !comparing && candidate.continues(run, position));
                if let Some(run) = run {
                    run.count += 1;
                    run.places[0].last.clone_from(&candidate.there[0].last);
                } else {
                    latest.insert(candidate.to, part_connections.len());
                    part_connections.push(PartConnection::new(position, candidate));
                }
            }
        }

        let sources = linked
            .iter()
            .filter(|(_, direct)| *direct)
            .map(|(to, _)| to.namespace())
            .collect::<BTreeSet<_>>();
        let mut connections = choose(self.itself);
        connections.retain(|candidate| {
            candidate.via.is_none() || !sources.contains(candidate.to.namespace())
        });
        let mut elsewhere = choose(self.elsewhere);
        elsewhere.retain(|candidate| {
            !linked.iter().any(|(to, _)| *to == candidate.to)
                && !connections.iter().any(|known| known.to == candidate.to)
        });
        connections.extend(elsewhere);
        let connections = connections.into_iter().map(EntryConnection::from);
        (part_connections, connections.collect())
    }
}

impl<'a> Candidate<'a> {
    fn new(connection: &'a Connection, rank: usize, there: Vec<Place>) -> Self {
        Self {
            to: &connection.reference,
            via: connection.via.as_ref(),
            mappings: connection.mappings.iter().collect(),
            rank,
            here: Vec::new(),
            there,
            details: None,
        }
    }

    fn continues(&self, run: &PartConnection, position: usize) -> bool {
        run.first + run.count == position
            && run.via.as_ref() == self.via
            && run.mappings.iter().eq(self.mappings.iter().copied())
            && matches!(
                (run.places.as_slice(), self.there.as_slice()),
                ([known], [next])
                    if next.follows(known) && known.count() == Some(run.count) && next.count() == Some(1)
            )
    }
}

impl PartConnection {
    fn new(first: usize, candidate: &Candidate<'_>) -> Self {
        let details = candidate.details.as_ref();
        Self {
            first,
            count: 1,
            to: candidate.to.clone(),
            via: candidate.via.cloned(),
            mappings: candidate.mappings.iter().copied().cloned().collect(),
            places: candidate.there.clone(),
            title: details.and_then(|details| details.titles.first().cloned()),
            date: details.and_then(|details| details.date.clone()),
        }
    }
}

impl From<Candidate<'_>> for EntryConnection {
    fn from(candidate: Candidate<'_>) -> Self {
        Self {
            to: candidate.to.clone(),
            via: candidate.via.cloned(),
            mappings: candidate.mappings.into_iter().cloned().collect(),
            here: candidate.here,
            there: candidate.there,
        }
    }
}

/// Keeps one candidate for each entry: direct ones before others at the same source, and the
/// counterpart's preferred view before its others.
fn choose(mut candidates: Vec<Candidate<'_>>) -> Vec<Candidate<'_>> {
    let direct = candidates
        .iter()
        .filter(|candidate| candidate.via.is_none())
        .map(|candidate| candidate.to.namespace())
        .collect::<BTreeSet<_>>();
    candidates
        .retain(|candidate| candidate.via.is_none() || !direct.contains(candidate.to.namespace()));
    candidates.sort_by_key(|candidate| candidate.rank);
    let mut chosen = Vec::<Candidate<'_>>::new();
    for candidate in candidates {
        match chosen.iter_mut().find(|known| known.to == candidate.to) {
            Some(known) if known.rank == candidate.rank && known.via == candidate.via => {
                extend(&mut known.here, candidate.here);
                extend(&mut known.there, candidate.there);
                extend(&mut known.mappings, candidate.mappings);
            }
            Some(_) => {}
            None => chosen.push(candidate),
        }
    }
    chosen
}

fn extend<T: PartialEq>(known: &mut Vec<T>, others: Vec<T>) {
    for other in others {
        if !known.contains(&other) {
            known.push(other);
        }
    }
}
