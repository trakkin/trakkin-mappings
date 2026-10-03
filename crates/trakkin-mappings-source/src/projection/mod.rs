mod descriptor;
mod item;
mod observation;
mod payload;
mod structure;
mod verify;

pub use descriptor::*;
pub use item::*;
pub use observation::*;
pub use payload::*;
pub use structure::*;
pub use verify::*;

use anyhow::{Context, Result};
use serde_json::Value;
use trakkin_mappings_language::{Identifier, NativeRef};

use crate::{
    registry::{SourceDefinition, definition},
    storage::{ObservationReader, Record},
};

pub trait Projection: Sync {
    fn describe<'a>(
        &self,
        observation: &mut Observation<'a>,
        payload: &'a Value,
        kind: &'a str,
        id: &str,
    ) -> Result<()>;

    fn media_class(&self, _kind: &str) -> Option<MediaClass> {
        None
    }

    fn targets(&self, kind: &str) -> &'static [&'static str];

    fn target(&self, kind: &str, target: &str) -> Option<TargetDescriptor>;

    fn observed_count(
        &self,
        observation: &Observation<'_>,
        _record: &Record,
        target: &str,
    ) -> Option<u64> {
        observation.counts.get(target).copied()
    }

    fn complete(&self, _observation: &Observation<'_>, _target: &str) -> bool {
        false
    }

    fn structure(
        &self,
        reader: &mut ObservationReader<'_>,
        observation: &Observation<'_>,
        record: &Record,
        target: &Identifier,
    ) -> Result<(bool, Vec<Unit>)>;

    fn fixtures(&self) -> Vec<(&'static str, Value, Value)>;
}

pub fn domains(namespace: &str) -> Option<&'static [&'static str]> {
    definition(namespace).map(|source| source.domains)
}

fn native_parts(reference: &NativeRef) -> Result<(&'static SourceDefinition, &str, &str)> {
    let source = definition(reference.namespace())
        .with_context(|| format!("unmirrored namespace {}", reference.namespace()))?;
    let (kind, id) = source.reference_parts(reference)?;
    Ok((source, kind, id))
}

pub fn observation_key(reference: &NativeRef) -> Result<String> {
    let (source, kind, id) = native_parts(reference)?;
    source.key(kind, id)
}

fn related_reference(
    root: &NativeRef,
    kind: &str,
    id: impl std::fmt::Display,
) -> Option<NativeRef> {
    definition(root.namespace())?
        .reference(kind, &id.to_string())
        .ok()
}
