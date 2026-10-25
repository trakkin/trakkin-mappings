use serde::{Deserialize, Serialize};
use trakkin_mappings_language::{Coordinates, NativeRef};

use super::native_parts;

pub use trakkin_mappings_language::Identifier as MediaClass;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationKind {
    Sequel,
    Prequel,
    Parent,
    Child,
    SideStory,
    Adaptation,
    Alternative,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum DimensionRole {
    View,
    Segment,
    Ordinal,
}

#[derive(Clone, Copy, Debug)]
pub struct TargetDescriptor {
    pub dimensions: &'static [(&'static str, DimensionRole)],
    pub comparable: bool,
    pub views: &'static [&'static str],
    pub extras: &'static [(&'static str, &'static str)],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DateMeaning {
    FirstRelease,
    Release,
}

pub struct KindDescriptor {
    pub media_class: Option<MediaClass>,
    pub date_meaning: DateMeaning,
    pub targets: &'static [&'static str],
}

impl TargetDescriptor {
    pub fn view_rank(&self, view: &str) -> usize {
        self.views
            .iter()
            .position(|preferred| *preferred == view)
            .unwrap_or(self.views.len())
    }

    pub fn extra(&self, at: &Coordinates) -> bool {
        self.extras
            .iter()
            .any(|(dimension, value)| at.get(*dimension).is_some_and(|found| found == value))
    }
}

pub fn kind_descriptor(reference: &NativeRef, kind: &str) -> Option<KindDescriptor> {
    let projection = native_parts(reference).ok()?.0.projection;
    Some(KindDescriptor {
        media_class: projection.media_class(kind),
        date_meaning: projection.date_meaning(kind),
        targets: projection.targets(kind),
    })
}

pub fn target_descriptor(
    reference: &NativeRef,
    kind: &str,
    target: &str,
) -> Option<TargetDescriptor> {
    native_parts(reference)
        .ok()?
        .0
        .projection
        .target(kind, target)
}
