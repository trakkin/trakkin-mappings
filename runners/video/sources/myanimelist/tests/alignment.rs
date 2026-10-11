use serde_json::json;
use trakkin_mappings_source::{
    projection::structure,
    registry::install,
    storage::{PostgresStore, with_observations},
    testing::{Database, publish},
};

#[test]
fn alignment_joins_details_to_the_numbered_sequence() {
    install(&[source_myanimelist::ANIME]);
    let database = Database::start();
    let url = database.url.as_str();
    let mut store = PostgresStore::connect(url, "net.myanimelist", &["anime"]).unwrap();
    store.begin().unwrap();
    publish(
        &mut store,
        &[(
            "anime:1",
            json!({"mal_id":1,"status":"Currently Airing","episodes":12,"episode_records":[{"mal_id":3,"title":"Third record","aired":"2026-02-01T00:00:00+00:00","duration":1441}]}),
            json!({}),
        )],
    );
    with_observations(url, |reader| {
        let root = "net.myanimelist://anime/1".parse()?;
        let target = "episode".parse()?;
        let structure = structure(reader, &root, &target)?;
        assert!(!structure.complete);
        assert_eq!(structure.units.len(), 12);
        let episode = &structure.units[2];
        assert_eq!(episode.native_id.as_deref(), Some("3"));
        assert!(episode.reference.is_none());
        assert_eq!(episode.at[&target], "3");
        assert_eq!(episode.details.date.as_deref(), Some("2026-02-01"));
        assert_eq!(episode.details.duration_seconds, Some(1441));
        Ok(())
    })
    .unwrap();
}
