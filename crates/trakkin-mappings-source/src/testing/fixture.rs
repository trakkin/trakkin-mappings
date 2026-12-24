use anyhow::{Result, bail};
use chrono::{Days, NaiveDate};
use serde_json::{Value, json};
use trakkin_mappings_language::Identifier;

use crate::{
    Source,
    projection::{
        DateMeaning, DimensionRole, MediaClass, Observation, Projection, Released,
        TargetDescriptor, TitleKind, Unit, UnitDetails, coords, sequence, text_fields,
    },
    registry::{Catalogue, SourceDefinition, numeric_key},
    storage::{ObservationReader, Record},
};

const CATALOGUES: &[Catalogue] = &[Catalogue::new("item", &["item", "part"])];

pub static SOURCES: [SourceDefinition; 2] = [source("example.left"), source("example.right")];

pub static SEASONS: Fixture = Fixture {
    series: &[
        ("order", DimensionRole::View),
        ("season", DimensionRole::Segment),
        ("episode", DimensionRole::Ordinal),
    ],
};

pub static DISCS: Fixture = Fixture {
    series: &[
        ("volume", DimensionRole::Segment),
        ("disc", DimensionRole::Segment),
        ("episode", DimensionRole::Ordinal),
    ],
};

pub struct Fixture {
    series: &'static [(&'static str, DimensionRole)],
}

pub const fn source(namespace: &'static str) -> SourceDefinition {
    SourceDefinition {
        namespace,
        icon_url: None,
        attribution: None,
        coordination_key: None,
        domains: &["item", "part"],
        catalogues: CATALOGUES,
        open,
        record_key: numeric_key,
        projection: &SEASONS,
        projection_id: "fixture",
        projection_revision: 1,
    }
}

pub fn install() {
    crate::registry::install(&SOURCES);
}

fn open(_: Catalogue) -> Result<Box<dyn Source>> {
    bail!("fixture sources have no upstream to synchronize")
}

/// Lists the units that `groups` describe by the position they share.
fn grouped(groups: &[Value], target: &Identifier) -> Result<Vec<Unit>> {
    let mut units = Vec::new();
    for group in groups {
        let shared = coords(
            &group["at"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(name, value)| Some((name.as_str(), value.as_str()?.to_owned())))
                .collect::<Vec<_>>(),
        );
        let titles = group["titles"].as_array().map_or(&[][..], Vec::as_slice);
        let first = group["date"]
            .as_str()
            .map(str::parse::<NaiveDate>)
            .transpose()?;
        let count = group["count"].as_u64().unwrap_or(titles.len() as u64);
        for (index, mut unit) in sequence(target, count)?.into_iter().enumerate() {
            unit.at.extend(shared.clone());
            unit.details = UnitDetails {
                titles: titles
                    .get(index)
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .into_iter()
                    .collect(),
                date: first.map(|date| (date + Days::new(7 * index as u64)).to_string()),
                duration_seconds: None,
            };
            units.push(unit);
        }
    }
    Ok(units)
}

impl Projection for Fixture {
    fn describe<'a>(
        &self,
        observation: &mut Observation<'a>,
        payload: &'a Value,
        _kind: &'a str,
        id: &str,
    ) -> Result<()> {
        observation.validate_id(id, payload["id"].as_u64())?;
        observation.kind = payload["kind"].as_str();
        observation.status = payload["status"].as_str();
        observation.first_date = payload["first_date"].as_str().map(str::to_owned);
        observation.source_url = payload["source_url"].as_str().map(str::to_owned);
        observation.image_url = payload["image"].as_str().map(str::to_owned);
        observation.title("title", TitleKind::English, payload["title"].as_str());
        observation.title(
            "native_title",
            TitleKind::Native,
            payload["native_title"].as_str(),
        );
        observation.text("format", payload["format"].as_str());
        observation.add_count("episode", payload["episodes"].as_u64());
        observation.add_count("chapter", payload["chapters"].as_u64());
        for link in payload["links"].as_array().into_iter().flatten() {
            if let Some(reference) = link.as_str() {
                observation.add_link(reference, "links");
            }
        }
        if let Some(tags) = payload.get("tags") {
            observation.fact("tags", tags.clone());
        }
        if let Some(units) = observation.metadata["released"]
            .as_u64()
            .and_then(std::num::NonZeroU64::new)
        {
            observation.released = Some(Released::Observed {
                units,
                revision: observation.revision,
            });
        }
        Ok(())
    }

    fn type_label(&self, kind: &str) -> &'static str {
        match kind {
            "film" => "Film",
            "book" => "Book",
            _ => "Show",
        }
    }

    fn coordinate_name(&self, dimension: &str, value: &str) -> Option<&'static str> {
        Some(match (dimension, value) {
            ("season", "0") => "Specials",
            ("order", "official") => "Official order",
            ("order", "absolute") => "Absolute order",
            _ => return None,
        })
    }

    fn media_class(&self, kind: &str) -> Option<MediaClass> {
        match kind {
            "film" | "show" | "series" | "programme" => "video".parse().ok(),
            "book" => "print".parse().ok(),
            _ => None,
        }
    }

    fn date_meaning(&self, kind: &str) -> DateMeaning {
        if kind == "film" {
            DateMeaning::Release
        } else {
            DateMeaning::FirstRelease
        }
    }

    fn targets(&self, kind: &str) -> &'static [&'static str] {
        match kind {
            "show" | "series" | "programme" => &["episode"],
            "book" => &["chapter"],
            _ => &[],
        }
    }

    fn target(&self, kind: &str, target: &str) -> Option<TargetDescriptor> {
        let (dimensions, views): (&'static [(&str, DimensionRole)], &'static [&str]) =
            match (kind, target) {
                ("show", "episode") => (&[("episode", DimensionRole::Ordinal)], &[]),
                ("book", "chapter") => (&[("chapter", DimensionRole::Ordinal)], &[]),
                ("item" | "series", "episode") => (self.series, &["official", "absolute"]),
                ("programme", "episode") => (
                    &[
                        ("season", DimensionRole::Segment),
                        ("episode", DimensionRole::Ordinal),
                    ],
                    &[],
                ),
                _ => return None,
            };
        Some(TargetDescriptor {
            dimensions,
            comparable: true,
            views,
            extras: &[("season", "0")],
        })
    }

    fn complete(&self, observation: &Observation<'_>, _target: &str) -> bool {
        observation.status == Some("finished")
    }

    fn structure(
        &self,
        reader: &mut ObservationReader<'_>,
        observation: &Observation<'_>,
        record: &Record,
        target: &Identifier,
    ) -> Result<(bool, Vec<Unit>)> {
        if let Some(groups) = record.payload["groups"].as_array() {
            return Ok((true, grouped(groups, target)?));
        }
        let ordered = observation.kind == Some("series");
        if !ordered && observation.kind != Some("programme") {
            let count = match observation.released {
                Some(Released::Observed { units, .. }) => units.get(),
                _ => observation
                    .counts
                    .get(target.as_str())
                    .copied()
                    .unwrap_or(0),
            };
            return Ok((true, sequence(target, count)?));
        }
        let namespace = observation.reference.namespace();
        let keys = record.payload["parts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
            .map(|id| format!("part:{id}"))
            .collect::<Vec<_>>();
        let keys = keys.iter().map(String::as_str).collect::<Vec<_>>();
        let mut units = Vec::new();
        for part in reader.get_many(namespace, &keys)? {
            let season = part.payload["number"].as_u64().unwrap_or(0).to_string();
            for episode in part.payload["episodes"].as_array().into_iter().flatten() {
                let mut at = vec![
                    ("season", season.clone()),
                    (
                        "episode",
                        episode["number"].as_u64().unwrap_or(0).to_string(),
                    ),
                ];
                if ordered {
                    at.push(("order", "official".to_owned()));
                }
                let mut unit = Unit::new(coords(&at));
                unit.details = UnitDetails {
                    titles: text_fields(episode, &["title"])
                        .map(str::to_owned)
                        .collect(),
                    date: episode["date"].as_str().map(str::to_owned),
                    duration_seconds: None,
                };
                if let Some(id) = episode["id"].as_u64() {
                    unit.reference = Some(format!("{namespace}://episode/{id}").parse()?);
                }
                units.push(unit);
            }
        }
        Ok((true, units))
    }

    fn fixtures(&self) -> Vec<(&'static str, Value, Value)> {
        vec![
            (
                "item:1",
                json!({"id":1,"kind":"film","title":"Film","first_date":"2025-01-01",
                    "tags":["live"],"links":["example.registry://title/1"]}),
                Value::Null,
            ),
            (
                "item:2",
                json!({"id":2,"kind":"show","title":"Show","episodes":2,"status":"finished"}),
                Value::Null,
            ),
            (
                "item:3",
                json!({"id":3,"kind":"series","title":"Series","parts":[4]}),
                Value::Null,
            ),
            (
                "part:4",
                json!({"id":4,"kind":"part","number":1,"episodes":[
                    {"id":5,"number":1,"date":"2025-01-01"},
                    {"id":6,"number":2,"date":"2025-01-08"}]}),
                json!({"parent":"item:3"}),
            ),
            (
                "item:7",
                json!({"id":7,"kind":"book","title":"Book","chapters":3}),
                Value::Null,
            ),
        ]
    }
}
