use std::{
    collections::{BTreeMap, HashMap},
    hash::{DefaultHasher, Hash, Hasher},
    num::NonZeroU64,
    ops::Range,
};

use anyhow::{Context, Result, ensure};
use chrono::{Datelike, NaiveDate};
use futures_util::TryStreamExt;
use serde::de::{DeserializeOwned, IntoDeserializer, value::Error as ValueError};
use sqlx::{PgConnection, Row, postgres::PgRow, types::Json};
use trakkin_mappings_language::{Identifier, NativeRef};
use trakkin_mappings_source::{
    projection::{ItemTarget, RelationKind, Shape, TitleKind},
    registry::{definition, registered},
};
use unicode_normalization::UnicodeNormalization;

use crate::{Progress, run::Step};

const SHORT_NAME: usize = 8;
const SHORTEST_PART: usize = 5;
const YEARS: Range<i32> = 1900..2100;

/// A tag tells something about an entry when no more than one in this many has it.
const TELLING_TAG: usize = 4;

/// A title without its case, spacing, punctuation and accents.
pub(crate) type TitleKey = NonZeroU64;

/// Every entry of every source, held in memory for one run.
#[derive(Default)]
pub(crate) struct Catalog {
    pub entries: Vec<Entry>,
    pub sources: Vec<&'static str>,
    pub revisions: BTreeMap<String, i64>,
    classes: Vec<String>,
    index: HashMap<u64, u32>,
    tagged: HashMap<TitleKey, usize>,
}

pub(crate) struct Entry {
    pub reference: NativeRef,
    pub source: u8,
    pub class: u8,
    pub shape: Shape,
    pub first: Option<i32>,
    pub last: Option<i32>,
    pub names: Vec<Name>,
    pub tags: Vec<TitleKey>,
    pub links: Vec<u64>,
    /// IDs that services without entries here gave the work, each with the kind of ID it is.
    pub identifiers: Vec<(u64, u64)>,
    pub relations: Vec<(RelationKind, u64)>,
    pub targets: Vec<(Identifier, ItemTarget)>,
}

pub(crate) struct Name {
    pub kind: TitleKind,
    pub key: TitleKey,
    /// So short that unrelated works share it by chance.
    pub short: bool,
    /// The name without its last words, longest first, and how many letters are left.
    pub prefixes: Box<[(TitleKey, usize)]>,
    /// The name without its first words.
    pub suffixes: Box<[TitleKey]>,
}

/// A place in a shared episode. Each service fills it at most once.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct Slot(u8);

impl Entry {
    pub fn slot(&self) -> Slot {
        Slot(self.source * 2 + u8::from(self.container()))
    }

    pub fn container(&self) -> bool {
        self.shape == Shape::Container
    }

    /// Whether the entry is one unit, such as a film, so that it and its only unit are the same.
    pub fn single(&self) -> bool {
        match self.shape {
            Shape::Single => true,
            Shape::Container => false,
            Shape::Run => self
                .targets
                .iter()
                .all(|(_, target)| !target.comparable || target.count == Some(1)),
        }
    }

    /// Whether another service has both works, but as different ones.
    pub fn differs(&self, other: &Self) -> bool {
        let ours = self.identifiers.iter();
        ours.clone()
            .any(|(kind, _)| other.identifiers.iter().any(|(theirs, _)| kind == theirs))
            && !ours.clone().any(|one| other.identifiers.contains(one))
    }
}

impl Catalog {
    pub async fn load(
        conn: &mut PgConnection,
        classes: &[String],
        step: &Step<'_>,
    ) -> Result<Self> {
        let mut catalog = Self {
            classes: classes.to_vec(),
            ..Self::default()
        };
        catalog.revisions = revisions(conn).await?;
        for source in registered() {
            if !catalog.revisions.contains_key(source.namespace) {
                continue;
            }
            catalog.read(conn, source.namespace).await?;
            step(Progress::Reading(catalog.entries.len()))?;
        }
        Ok(catalog)
    }

    pub fn push(&mut self, entry: Entry) {
        self.index.insert(
            fingerprint(entry.reference.as_str()),
            self.entries.len() as u32,
        );
        for tag in &entry.tags {
            *self.tagged.entry(*tag).or_default() += 1;
        }
        self.entries.push(entry);
    }

    pub fn find(&self, reference: u64) -> Option<u32> {
        self.index.get(&reference).copied()
    }

    /// Whether so few entries have a tag that sharing it means something.
    pub fn telling(&self, tag: TitleKey) -> bool {
        self.tagged[&tag] * TELLING_TAG <= self.entries.len()
    }

    pub fn get(&self, index: u32) -> &Entry {
        &self.entries[index as usize]
    }

    async fn read(&mut self, conn: &mut PgConnection, source: &'static str) -> Result<()> {
        let number = u8::try_from(self.sources.len())?;
        self.sources.push(source);
        let mut keys = HashMap::new();
        let mut rows = sqlx::query(
            "SELECT
                 key, reference, media_class, shape,
                 first_date - DATE '0001-01-01' + 1 AS first_day,
                 last_date - DATE '0001-01-01' + 1 AS last_day,
                 facts -> 'tags' AS tags
             FROM ingestion.item WHERE source = $1 ORDER BY key",
        )
        .bind(source)
        .fetch(&mut *conn);
        while let Some(row) = rows.try_next().await? {
            let class = row.try_get::<&str, _>("media_class")?;
            let Some(class) = self.classes.iter().position(|known| known == class) else {
                continue;
            };
            keys.insert(row.try_get::<String, _>("key")?, self.entries.len());
            self.push(Entry {
                reference: row.try_get::<&str, _>("reference")?.parse()?,
                source: number,
                class: u8::try_from(class)?,
                shape: variant(row.try_get("shape")?)?,
                first: row.try_get("first_day")?,
                last: row.try_get("last_day")?,
                names: Vec::new(),
                tags: row
                    .try_get::<Option<Json<Vec<String>>>, _>("tags")?
                    .into_iter()
                    .flat_map(|tags| tags.0)
                    .filter_map(|tag| title_key(&tag))
                    .collect(),
                links: Vec::new(),
                identifiers: Vec::new(),
                relations: Vec::new(),
                targets: Vec::new(),
            });
        }
        drop(rows);
        self.attach(
            conn,
            "SELECT key, kind, normalized FROM ingestion.item_title
             WHERE source = $1 ORDER BY key, position",
            source,
            &keys,
            |entry, row| {
                let kind = variant(row.try_get("kind")?)?;
                let normalized = row.try_get("normalized")?;
                for name in [Some(normalized), without_year(normalized, entry.first)] {
                    let parts = entry.shape == Shape::Run;
                    entry
                        .names
                        .extend(name.and_then(|name| Name::new(kind, name, parts)));
                }
                Ok(())
            },
        )
        .await?;
        self.attach(
            conn,
            "SELECT key, target, count, comparable, shape, complete FROM ingestion.item_target
             WHERE source = $1 ORDER BY key, target",
            source,
            &keys,
            |entry, row| {
                entry.targets.push((
                    row.try_get::<&str, _>("target")?.parse()?,
                    ItemTarget {
                        count: row
                            .try_get::<Option<i64>, _>("count")?
                            .map(u64::try_from)
                            .transpose()?,
                        comparable: row.try_get("comparable")?,
                        shape: variant(row.try_get("shape")?)?,
                        complete: row.try_get("complete")?,
                    },
                ));
                Ok(())
            },
        )
        .await?;
        self.attach(
            conn,
            "SELECT key, reference FROM ingestion.item_link
             WHERE source = $1 ORDER BY key, reference",
            source,
            &keys,
            |entry, row| {
                let reference = row.try_get::<&str, _>("reference")?;
                let link = fingerprint(reference);
                entry.links.push(link);
                if let Some((kind, _)) = reference.rsplit_once('/')
                    && !registered()
                        .iter()
                        .any(|source| kind.starts_with(source.namespace))
                {
                    entry.identifiers.push((fingerprint(kind), link));
                }
                Ok(())
            },
        )
        .await?;
        self.attach(
            conn,
            "SELECT key, kind, reference FROM ingestion.item_relation
             WHERE source = $1 ORDER BY key, position",
            source,
            &keys,
            |entry, row| {
                entry.relations.push((
                    variant(row.try_get("kind")?)?,
                    fingerprint(row.try_get("reference")?),
                ));
                Ok(())
            },
        )
        .await
    }

    async fn attach(
        &mut self,
        conn: &mut PgConnection,
        query: &'static str,
        source: &str,
        keys: &HashMap<String, usize>,
        add: impl Fn(&mut Entry, &PgRow) -> Result<()>,
    ) -> Result<()> {
        let mut rows = sqlx::query(query).bind(source).fetch(conn);
        while let Some(row) = rows.try_next().await? {
            if let Some(&index) = keys.get(row.try_get::<&str, _>("key")?) {
                add(&mut self.entries[index], &row)?;
            }
        }
        Ok(())
    }
}

impl Name {
    /// Only entries that can be part of a longer work need the parts of their names.
    pub fn new(kind: TitleKind, normalized: &str, parts: bool) -> Option<Self> {
        let starts = normalized
            .match_indices(' ')
            .map(|(at, _)| at)
            .collect::<Vec<_>>();
        let starts = if parts { starts.as_slice() } else { &[] };
        let known = |part: &str| {
            let letters = length(part);
            title_key(part)
                .filter(|_| letters >= SHORTEST_PART)
                .map(|key| (key, letters))
        };
        Some(Self {
            kind,
            key: title_key(normalized)?,
            short: length(normalized) < SHORT_NAME,
            prefixes: starts
                .iter()
                .rev()
                .filter_map(|&at| known(&normalized[..at]))
                .collect(),
            suffixes: starts
                .iter()
                .filter_map(|&at| Some(known(&normalized[at + 1..])?.0))
                .collect(),
        })
    }
}

/// The revision each source is at. Fails while one of them is being indexed.
pub(crate) async fn revisions(conn: &mut PgConnection) -> Result<BTreeMap<String, i64>> {
    let rows: Vec<(String, i64, bool, String)> = sqlx::query_as(
        "SELECT source, revision, key IS NULL AND NOT rebuilding AS finished, fingerprint
         FROM ingestion.projection_cursor",
    )
    .fetch_all(conn)
    .await?;
    let mut revisions = BTreeMap::new();
    for (source, revision, finished, fingerprint) in rows {
        let Some(definition) = definition(&source) else {
            continue;
        };
        ensure!(
            finished && definition.fingerprint() == fingerprint,
            "Index {source} before running discovery"
        );
        revisions.insert(source, revision);
    }
    Ok(revisions)
}

pub(crate) fn fingerprint(value: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn title_key(normalized: &str) -> Option<TitleKey> {
    let mut hasher = DefaultHasher::new();
    let mut empty = true;
    let letters = normalized.nfd().filter(|c| *c != ' ' && !is_accent(*c));
    for letter in letters {
        letter.hash(&mut hasher);
        empty = false;
    }
    (!empty).then(|| NonZeroU64::new(hasher.finish()).unwrap_or(NonZeroU64::MIN))
}

/// The name without the year that some services add to tell two works apart.
fn without_year(normalized: &str, first: Option<i32>) -> Option<&str> {
    let (name, year) = normalized.rsplit_once(' ')?;
    let year = year
        .parse::<i32>()
        .ok()
        .filter(|year| YEARS.contains(year))?;
    let known = first.and_then(NaiveDate::from_num_days_from_ce_opt);
    known
        .is_none_or(|first| first.year().abs_diff(year) <= 1)
        .then_some(name)
}

/// How much a name says. Scripts without letters need about a third of the characters.
fn length(normalized: &str) -> usize {
    let letters = normalized.chars().filter(|c| *c != ' ');
    letters.map(|c| if c < '\u{2e80}' { 1 } else { 3 }).sum()
}

/// The marks of Latin, Greek and Cyrillic letters, which services often leave out. Those of other
/// scripts make a different sound.
fn is_accent(letter: char) -> bool {
    ('\u{300}'..='\u{36f}').contains(&letter)
}

fn variant<T: DeserializeOwned>(text: &str) -> Result<T> {
    T::deserialize(IntoDeserializer::<ValueError>::into_deserializer(text))
        .context("Unknown value in the source index")
}
