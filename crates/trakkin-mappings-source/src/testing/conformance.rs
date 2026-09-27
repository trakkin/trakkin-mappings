use std::collections::{BTreeMap, BTreeSet};

use trakkin_mappings_language::Identifier;

use super::{Database, publish};
use crate::{
    projection::*,
    registry::SourceDefinition,
    storage::{PostgresStore, index_native, with_observations},
};

pub fn conformance(sources: &'static [SourceDefinition]) {
    crate::registry::install(sources);
    let db = Database::start();
    let url = db.url.as_str();
    let mut expected = BTreeMap::new();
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
                let kind = observation.kind.expect("fixture kind");
                if let Some(item) = observation.item(&record)? {
                    expected.insert(reference.clone(), item);
                }
                for &target in observation.targets {
                    let description =
                        target_descriptor(&reference, kind, target).expect("target descriptor");
                    assert_eq!(description.dimensions, [target], "{reference} {target}");
                    let structure = structure(reader, &reference, &target.parse()?)?;
                    assert!(
                        !structure.units.is_empty(),
                        "empty fixture: {reference} {target}"
                    );
                    let mut unique = BTreeSet::new();
                    for unit in structure.units {
                        assert_eq!(unit.at.len(), description.dimensions.len());
                        for name in description.dimensions {
                            let value = &unit.at[&name.parse::<Identifier>()?];
                            assert_eq!(value.parse::<i64>()?.to_string(), *value);
                        }
                        assert!(
                            unique.insert(unit.at),
                            "duplicate coordinates: {reference} {target}"
                        );
                    }
                }
            }
            Ok(())
        })
        .unwrap();
        writer.finish().unwrap();
        index_native(url, source.namespace).unwrap();
    }
    let actual: Vec<Item> = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            use sqlx::Connection;
            let mut conn = sqlx::PgConnection::connect(url).await.unwrap();
            let mut items = Vec::new();
            for source in sources {
                items.extend(
                    crate::storage::read_items(&mut conn, source.namespace)
                        .await
                        .unwrap(),
                );
            }
            items
        });
    assert_eq!(
        expected,
        actual
            .into_iter()
            .map(|item| (item.reference.clone(), item))
            .collect()
    );
}
