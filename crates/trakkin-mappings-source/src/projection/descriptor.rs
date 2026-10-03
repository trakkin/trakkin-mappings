use trakkin_mappings_language::NativeRef;

use super::native_parts;

pub use trakkin_mappings_language::Identifier as MediaClass;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum DimensionRole {
    Segment,
    Ordinal,
}

#[derive(Clone, Copy, Debug)]
pub struct TargetDescriptor {
    pub dimensions: &'static [(&'static str, DimensionRole)],
    pub comparable: bool,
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
