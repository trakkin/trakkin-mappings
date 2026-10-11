use std::{collections::BTreeMap, num::NonZeroU64};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use trakkin_mappings_language::NativeRef;

use super::{
    Link, MediaClass, RelationKind, native_parts, public_https_url, related_reference, release_date,
};
use crate::storage::Record;

#[derive(Debug, Serialize)]
pub struct Observation<'a> {
    pub reference: &'a NativeRef,
    pub native_id: &'a str,
    pub revision: i64,
    pub hash: &'a str,
    #[serde(skip)]
    pub metadata: &'a Value,
    pub state: State,
    pub kind: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_class: Option<MediaClass>,
    pub targets: &'static [&'static str],
    #[serde(serialize_with = "title_texts")]
    pub titles: Vec<Title<'a>>,
    pub first_date: Option<String>,
    pub last_date: Option<String>,
    pub year: Option<u64>,
    pub status: Option<&'a str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub counts: BTreeMap<&'static str, u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub released: Option<Released>,
    pub parent: Option<NativeRef>,
    pub relations: Vec<Relation<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    pub poster_url: Option<String>,
    #[serde(skip)]
    pub facts: Map<String, Value>,
    #[serde(skip)]
    pub fields: Map<String, Value>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Released {
    Observed {
        units: NonZeroU64,
        revision: i64,
    },
    Historical {
        units: NonZeroU64,
        revision: Option<i64>,
    },
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TitleKind {
    Native,
    Romanized,
    English,
    Alias,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Title<'a> {
    pub kind: TitleKind,
    pub text: &'a str,
}

#[derive(Debug, Serialize)]
pub struct Relation<'a> {
    pub kind: &'a str,
    pub normalized: RelationKind,
    pub reference: NativeRef,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Present,
    Deleted,
    Invalid,
}

impl<'a> Observation<'a> {
    pub fn project(reference: &'a NativeRef, record: &'a Record) -> Result<Self> {
        let (source, kind, id) = native_parts(reference)?;
        ensure!(
            record.key == source.key(kind, id)?,
            "observation does not match {reference}"
        );
        let mut observation = Self {
            reference,
            native_id: id,
            revision: record.revision,
            hash: &record.hash,
            metadata: &record.metadata,
            state: State::Deleted,
            kind: None,
            media_class: None,
            targets: &[],
            titles: Vec::new(),
            first_date: None,
            last_date: None,
            year: None,
            status: None,
            counts: BTreeMap::new(),
            released: None,
            parent: None,
            relations: Vec::new(),
            links: Vec::new(),
            source_url: None,
            poster_url: None,
            facts: Map::new(),
            fields: Map::new(),
        };
        if record.deleted {
            return Ok(observation);
        }
        observation.state = State::Present;
        observation.kind = Some(kind);
        observation.parent = record.metadata["parent"]
            .as_str()
            .and_then(|key| source.reference_for_key(key).ok());
        source
            .projection
            .describe(&mut observation, &record.payload, kind, id)?;
        if let Some(kind) = observation.kind {
            observation.media_class = source.projection.media_class(kind);
            observation.targets = source.projection.targets(kind);
        }
        observation.source_url = observation.source_url.as_deref().and_then(public_https_url);
        observation.first_date = observation
            .first_date
            .as_deref()
            .and_then(release_date)
            .map(str::to_owned);
        observation.last_date = observation
            .last_date
            .as_deref()
            .and_then(release_date)
            .map(str::to_owned);
        observation.year = observation
            .year
            .or_else(|| observation.first_date.as_deref()?.get(..4)?.parse().ok())
            .filter(|year| (1000..=9999).contains(year));
        observation.text("status", observation.status);
        if let Some(year) = observation.year {
            observation.fields.insert("year".into(), year.into());
        }
        for (axis, count) in &observation.counts {
            observation
                .fields
                .entry(format!("{axis}_count"))
                .or_insert((*count).into());
        }
        observation.links.sort_unstable();
        observation.links.dedup();
        observation
            .relations
            .sort_unstable_by(|a, b| (a.kind, &a.reference).cmp(&(b.kind, &b.reference)));
        observation
            .relations
            .dedup_by(|a, b| a.kind == b.kind && a.reference == b.reference);
        Ok(observation)
    }

    pub fn validate_id(&self, expected: &str, actual: Option<impl ToString>) -> Result<()> {
        ensure!(
            actual.is_some_and(|id| id.to_string() == expected),
            "saved payload ID does not match {}",
            self.reference
        );
        Ok(())
    }

    pub fn add_link(&mut self, reference: &str, field: &str) {
        if let Ok(reference) = reference.parse() {
            self.links.push(Link {
                reference,
                field: field.into(),
            });
        }
    }

    pub fn text(&mut self, name: &str, value: Option<&str>) {
        if let Some(text) =
            value.filter(|s| !s.trim().is_empty() && !s.contains('\0') && s.len() <= 1024)
        {
            self.fields.insert(name.into(), text.into());
        }
    }

    pub fn number(&mut self, name: &str, value: &Value) {
        if value.is_number() {
            self.fields.insert(name.into(), value.clone());
        }
    }

    pub fn title(&mut self, name: &str, kind: TitleKind, value: Option<&'a str>) {
        self.text(name, value);
        self.add_titles(kind, value);
    }

    pub fn fact(&mut self, name: &str, value: impl Into<Value>) {
        self.facts.insert(name.into(), value.into());
    }

    pub fn add_count(&mut self, unit: &'static str, count: Option<u64>) {
        if let Some(count) = count.filter(|&count| count > 0) {
            self.counts.insert(unit, count);
        }
    }

    pub fn add_titles(&mut self, kind: TitleKind, titles: impl IntoIterator<Item = &'a str>) {
        for text in titles {
            if !text.trim().is_empty() && !self.titles.iter().any(|title| title.text == text) {
                self.titles.push(Title { kind, text });
            }
        }
    }

    pub fn title_texts(&self) -> Vec<&'a str> {
        self.titles.iter().map(|title| title.text).collect()
    }

    pub fn add_relation(
        &mut self,
        label: &'a Value,
        normalized: RelationKind,
        kind: &str,
        id: &Value,
    ) {
        if let (Some(kind_label), Some(id)) = (label.as_str(), id.as_u64())
            && let Some(reference) = related_reference(self.reference, kind, id)
        {
            self.relations.push(Relation {
                kind: kind_label,
                normalized,
                reference,
            });
        }
    }
}

impl Released {
    pub fn units(self) -> Option<u64> {
        match self {
            Self::Observed { units, .. } | Self::Historical { units, .. } => Some(units.get()),
            Self::Unavailable => None,
        }
    }
}

impl TitleKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Romanized => "romanized",
            Self::English => "english",
            Self::Alias => "alias",
        }
    }
}

fn title_texts<S: serde::Serializer>(
    titles: &[Title<'_>],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(titles.iter().map(|title| title.text))
}
