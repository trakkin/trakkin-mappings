use std::collections::BTreeMap;

use trakkin_mappings_language::{Digest, domain_digest};
use trakkin_mappings_source::{registry::definition, storage::Pins};

// Bump this when discovery would propose something different from the same rules and records.
// Open suggestions and cached evidence from the old behavior are then thrown away.
pub(crate) const DISCOVERY_REVISION: i32 = 1;

pub(crate) struct Engine {
    pub fingerprint: Digest,
    pub projections: BTreeMap<String, String>,
}

impl Engine {
    pub fn for_pins(pins: &Pins) -> Self {
        let projections = pins
            .revisions()
            .keys()
            .map(|source| {
                let definition = definition(source).expect("pinned projection");
                (source.clone(), definition.fingerprint())
            })
            .collect();
        let inputs = serde_json::to_vec(&(DISCOVERY_REVISION, crate::rules::ENGINE, &projections))
            .expect("projection fingerprints serialize");
        Self {
            fingerprint: domain_digest("trakkin:discovery-engine:v1", &inputs),
            projections,
        }
    }
}

#[cfg(test)]
mod tests {
    use trakkin_mappings_source::testing::fixture;

    use super::*;

    #[test]
    fn engine_depends_on_participating_projections_not_record_revisions() {
        fixture::install();
        let engine = |source: &str, revision| {
            Engine::for_pins(&Pins::new(BTreeMap::from([(source.to_owned(), revision)])))
        };
        let left = engine("example.left", 1);
        assert_eq!(left.fingerprint, engine("example.left", 23).fingerprint);
        assert_ne!(left.fingerprint, engine("example.right", 1).fingerprint);
    }
}
