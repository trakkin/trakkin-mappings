use std::collections::{BTreeMap, BTreeSet};

use sqlx::PgConnection;
use trakkin_mappings_language::{
    Alignment, Digest, Fragment, Interval, Meaning, NativeRef, Polarity, compare_upper_bounds,
};

use super::{Index, indexed_digest, reference_hash};
use crate::{Commit, Error, Result};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Connection {
    pub reference: NativeRef,
    pub via: Option<NativeRef>,
    pub mappings: Vec<Digest>,
    pub span: Span,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Span {
    Positional(Box<Fragment>),
    Collective {
        here: Vec<Interval>,
        there: Vec<Interval>,
    },
}

struct Mapping {
    id: Digest,
    meaning: Meaning,
}

#[derive(Default)]
struct Mappings {
    all: Vec<Mapping>,
    by_reference: BTreeMap<NativeRef, Vec<usize>>,
}

impl Index {
    pub async fn connections(
        &self,
        references: &[NativeRef],
        expected: Option<&Commit>,
    ) -> Result<BTreeMap<NativeRef, Vec<Connection>>> {
        let mut tx = self.read_transaction().await?;
        let (_, generation) = self.capture(&mut tx, expected).await?;
        let direct = Mappings::read(&mut tx, generation, references.iter().collect()).await?;
        let hubs = references
            .iter()
            .flat_map(|reference| direct.from(reference))
            .map(|step| step.reference)
            .collect::<BTreeSet<_>>();
        let further = Mappings::read(&mut tx, generation, hubs.iter().collect()).await?;
        tx.commit().await?;
        let onward = hubs
            .iter()
            .map(|hub| (hub, further.from(hub)))
            .collect::<BTreeMap<_, _>>();
        Ok(references
            .iter()
            .map(|reference| (reference.clone(), direct.follow(reference, &onward)))
            .collect())
    }
}

impl Mappings {
    async fn read(
        connection: &mut PgConnection,
        generation: i64,
        references: BTreeSet<&NativeRef>,
    ) -> Result<Self> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, payload FROM corpus.assertion
             WHERE
                 generation = $1 AND id IN (
                     SELECT r.id FROM corpus.native_reference AS r
                     WHERE r.generation = $1 AND r.reference_hash = ANY($2)
                 )
             ORDER BY id",
        )
        .bind(generation)
        .bind(
            references
                .into_iter()
                .map(reference_hash)
                .collect::<Vec<_>>(),
        )
        .fetch_all(connection)
        .await?;
        let mut mappings = Self::default();
        for (position, (id, payload)) in rows.into_iter().enumerate() {
            let meaning = Meaning::from_canonical_json(&payload)
                .ok_or(Error::Rebuild("invalid indexed meaning"))?;
            let intervals = meaning.left.iter().chain(&meaning.right);
            for root in intervals.map(|interval| interval.domain.root()) {
                let known = mappings.by_reference.entry(root.clone()).or_default();
                if known.last() != Some(&position) {
                    known.push(position);
                }
            }
            mappings.all.push(Mapping {
                id: indexed_digest(id)?,
                meaning,
            });
        }
        Ok(mappings)
    }

    fn of(&self, reference: &NativeRef) -> impl Iterator<Item = &Mapping> {
        let found = self.by_reference.get(reference).into_iter().flatten();
        found.map(|&position| &self.all[position])
    }

    fn from(&self, reference: &NativeRef) -> Vec<Connection> {
        self.of(reference)
            .flat_map(|mapping| mapping.from(reference))
            .collect()
    }

    fn follow(
        &self,
        reference: &NativeRef,
        onward: &BTreeMap<&NativeRef, Vec<Connection>>,
    ) -> Vec<Connection> {
        let denied = self
            .of(reference)
            .filter(|mapping| mapping.meaning.operator.polarity == Polarity::Reject)
            .flat_map(|mapping| mapping.meaning.left.iter().chain(&mapping.meaning.right))
            .map(|interval| interval.domain.root())
            .collect::<BTreeSet<_>>();
        let steps = self.from(reference);
        let mut connections = steps.clone();
        for step in &steps {
            for next in &onward[&step.reference] {
                if next.reference.namespace() == reference.namespace()
                    || denied.contains(&next.reference)
                {
                    continue;
                }
                if let Some(span) = step.span.then(&next.span) {
                    connections.push(Connection {
                        reference: next.reference.clone(),
                        via: Some(step.reference.clone()),
                        mappings: [&step.mappings[..], &next.mappings].concat(),
                        span,
                    });
                }
            }
        }
        connections
    }
}

impl Mapping {
    fn from(&self, reference: &NativeRef) -> Vec<Connection> {
        if self.meaning.operator.polarity == Polarity::Reject {
            return Vec::new();
        }
        let connection = |reference: &NativeRef, span| Connection {
            reference: reference.clone(),
            via: None,
            mappings: vec![self.id.clone()],
            span,
        };
        let root = |interval: &Interval| interval.domain.root().clone();
        match &self.meaning.alignment {
            Alignment::Positional(fragments) => fragments
                .iter()
                .flat_map(|fragment| [fragment.clone(), fragment.reversed()])
                .filter(|fragment| {
                    root(&fragment.origin) == *reference && root(&fragment.target) != *reference
                })
                .map(|fragment| {
                    connection(&root(&fragment.target), Span::Positional(fragment.into()))
                })
                .collect(),
            Alignment::Collective => {
                let sides = [&self.meaning.left, &self.meaning.right];
                let mut found = Vec::new();
                for (side, other) in [(sides[0], sides[1]), (sides[1], sides[0])] {
                    let here = side
                        .iter()
                        .filter(|interval| root(interval) == *reference)
                        .cloned()
                        .collect::<Vec<_>>();
                    if here.is_empty() {
                        continue;
                    }
                    let mut entries = BTreeMap::<_, Vec<_>>::new();
                    for interval in other.iter().filter(|interval| root(interval) != *reference) {
                        entries
                            .entry(root(interval))
                            .or_default()
                            .push(interval.clone());
                    }
                    found.extend(entries.into_iter().map(|(entry, there)| {
                        let here = here.clone();
                        connection(&entry, Span::Collective { here, there })
                    }));
                }
                found
            }
        }
    }
}

impl Span {
    fn then(&self, next: &Self) -> Option<Self> {
        match (self, next) {
            (Self::Positional(first), Self::Positional(second)) => {
                let shared = shared(&first.target, &second.origin)?;
                Some(Self::Positional(Box::new(Fragment {
                    origin: carry(&first.reversed(), &shared),
                    target: carry(second, &shared),
                    slope: &first.slope * &second.slope,
                })))
            }
            (Self::Positional(first), Self::Collective { here, there }) => {
                let back = first.reversed();
                Self::collective(
                    here.iter()
                        .filter_map(|interval| {
                            Some(carry(&back, &shared(&first.target, interval)?))
                        })
                        .collect(),
                    there.clone(),
                )
            }
            (Self::Collective { here, there }, Self::Positional(second)) => Self::collective(
                here.clone(),
                there
                    .iter()
                    .filter_map(|interval| Some(carry(second, &shared(interval, &second.origin)?)))
                    .collect(),
            ),
            (
                Self::Collective { here, there },
                Self::Collective {
                    here: middle,
                    there: beyond,
                },
            ) => there
                .iter()
                .any(|interval| middle.iter().any(|other| interval.overlaps(other)))
                .then(|| Self::Collective {
                    here: here.clone(),
                    there: beyond.clone(),
                }),
        }
    }

    fn collective(here: Vec<Interval>, there: Vec<Interval>) -> Option<Self> {
        (!here.is_empty() && !there.is_empty()).then_some(Self::Collective { here, there })
    }
}

fn shared(left: &Interval, right: &Interval) -> Option<Interval> {
    left.overlaps(right).then(|| Interval {
        domain: left.domain.clone(),
        lower: (&left.lower).max(&right.lower).clone(),
        upper: [&left.upper, &right.upper]
            .into_iter()
            .min_by(|a, b| compare_upper_bounds(a.as_ref(), b.as_ref()))
            .cloned()
            .flatten(),
    })
}

fn carry(fragment: &Fragment, origin: &Interval) -> Interval {
    Interval {
        domain: fragment.target.domain.clone(),
        lower: fragment.map(&origin.lower),
        upper: origin.upper.as_ref().map(|upper| fragment.map(upper)),
    }
}
