use anyhow::{Result, bail};
use serde_json::{Value, json};
use trakkin_mappings_language::Identifier;

use crate::{
    Source,
    projection::{MediaClass, Observation, Projection, TargetDescriptor, Unit, sequence},
    registry::{SourceDefinition, numeric_key},
    storage::Record,
};

pub static SOURCES: [SourceDefinition; 2] = [source("example.left"), source("example.right")];

static FIXTURE: Fixture = Fixture;

struct Fixture;

pub const fn source(namespace: &'static str) -> SourceDefinition {
    SourceDefinition {
        namespace,
        icon_url: None,
        attribution: None,
        domains: &["item", "part"],
        open,
        record_key: numeric_key,
        projection: &FIXTURE,
        projection_id: "fixture",
        projection_revision: 1,
    }
}

pub fn install() {
    crate::registry::install(&SOURCES);
}

fn open() -> Result<Box<dyn Source>> {
    bail!("fixture sources have no upstream to synchronize")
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
        observation.poster_url = payload["poster"].as_str().map(str::to_owned);
        observation.title("title", payload["title"].as_str());
        observation.title("native_title", payload["native_title"].as_str());
        observation.text("format", payload["format"].as_str());
        observation.add_count("episode", payload["episodes"].as_u64());
        observation.add_count("chapter", payload["chapters"].as_u64());
        for link in payload["links"].as_array().into_iter().flatten() {
            if let Some(reference) = link.as_str() {
                observation.add_link(reference, "links");
            }
        }
        Ok(())
    }

    fn media_class(&self, kind: &str) -> Option<MediaClass> {
        match kind {
            "film" | "show" => "video".parse().ok(),
            "book" => "print".parse().ok(),
            _ => None,
        }
    }

    fn targets(&self, kind: &str) -> &'static [&'static str] {
        match kind {
            "show" => &["episode"],
            "book" => &["chapter"],
            _ => &[],
        }
    }

    fn target(&self, kind: &str, target: &str) -> Option<TargetDescriptor> {
        let dimensions: &'static [&str] = match (kind, target) {
            ("show", "episode") => &["episode"],
            ("book", "chapter") => &["chapter"],
            _ => return None,
        };
        Some(TargetDescriptor {
            dimensions,
            comparable: true,
        })
    }

    fn complete(&self, observation: &Observation<'_>, _target: &str) -> bool {
        observation.status == Some("finished")
    }

    fn structure(
        &self,
        observation: &Observation<'_>,
        _record: &Record,
        target: &Identifier,
    ) -> Result<(bool, Vec<Unit>)> {
        let count = observation
            .counts
            .get(target.as_str())
            .copied()
            .unwrap_or(0);
        Ok((true, sequence(target, count)?))
    }

    fn fixtures(&self) -> Vec<(&'static str, Value, Value)> {
        vec![
            (
                "item:1",
                json!({"id":1,"kind":"film","title":"Film","first_date":"2025-01-01",
                    "links":["example.registry://title/1"]}),
                Value::Null,
            ),
            (
                "item:2",
                json!({"id":2,"kind":"show","title":"Show","episodes":2,"status":"finished"}),
                Value::Null,
            ),
            (
                "part:4",
                json!({"id":4,"kind":"part"}),
                json!({"parent":"item:2"}),
            ),
            (
                "item:7",
                json!({"id":7,"kind":"book","title":"Book","chapters":3}),
                Value::Null,
            ),
        ]
    }
}
