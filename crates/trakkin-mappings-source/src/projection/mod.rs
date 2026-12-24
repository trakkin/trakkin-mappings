pub mod alignment;
mod descriptor;
mod item;
mod observation;
mod outline;
mod payload;
mod structure;
mod verify;

pub use descriptor::*;
pub use item::*;
pub use observation::*;
pub use outline::*;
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

    fn type_label(&self, kind: &str) -> &'static str;

    fn coordinate_name(&self, _dimension: &str, _value: &str) -> Option<&'static str> {
        None
    }

    fn media_class(&self, _kind: &str) -> Option<MediaClass> {
        None
    }

    fn date_meaning(&self, _kind: &str) -> DateMeaning {
        DateMeaning::FirstRelease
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

    fn structural_routes(&self, _kind: &str, _record: &Record) -> Value {
        Value::Null
    }

    fn member_details(&self, _member: &Record) -> Option<UnitDetails> {
        None
    }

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

/// Describes a target of a reference on its own, before its entry has told its kind.
pub fn selector(reference: &NativeRef, target: &str) -> Option<TargetDescriptor> {
    let (source, kind, _) = native_parts(reference).ok()?;
    source.projection.target(kind, target)
}

pub fn structural_fingerprint(source: &str, record: &Record) -> Result<String> {
    let source = definition(source).context("unmirrored namespace")?;
    let (kind, id) = source.key_parts(&record.key)?;
    let reference = source.reference(kind, id)?;
    let observation = Observation::project(&reference, record)?;
    structure_hash(source.projection, &observation, record)
}

fn structure_hash(
    projection: &dyn Projection,
    observation: &Observation<'_>,
    record: &Record,
) -> Result<String> {
    crate::content_hash(&serde_json::json!({
        "state": observation.state,
        "routes": projection.structural_routes(observation.kind.unwrap_or_default(), record),
        "counts": observation.counts, "status": observation.status,
        "released": observation.released.and_then(Released::units),
    }))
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
