use super::{Database, publish};
use crate::{
    projection::{Observation, State},
    registry::SourceDefinition,
    storage::{PostgresStore, with_observations},
};

pub fn conformance(sources: &'static [SourceDefinition]) {
    crate::registry::install(sources);
    let db = Database::start();
    let url = db.url.as_str();
    for source in sources {
        let fixtures = source.projection.fixtures();
        assert!(
            !fixtures.is_empty(),
            "missing fixtures for {}",
            source.namespace
        );
        let mut writer = PostgresStore::connect(url, source.namespace, source.domains).unwrap();
        writer.begin().unwrap();
        publish(&mut writer, &fixtures);
        with_observations(url, |reader| {
            for (key, _, _) in fixtures {
                let reference = source.reference_for_key(key)?;
                let record = reader.get(source.namespace, key)?.expect("saved fixture");
                let observation = Observation::project(&reference, &record)?;
                assert_eq!(observation.state, State::Present);
                assert!(observation.kind.is_some(), "missing kind: {reference}");
            }
            Ok(())
        })
        .unwrap();
        writer.finish().unwrap();
    }
}
