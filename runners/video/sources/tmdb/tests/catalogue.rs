use source_tmdb::Tmdb;
use trakkin_mappings_source::{
    SyncOptions,
    registry::{Catalogue, definition, install},
    storage::PostgresStore,
    sync,
    testing::Database,
};

#[test]
fn television_opens_only_the_complete_hierarchy() {
    install(&[source_tmdb::DEFINITION]);
    let source = definition("org.themoviedb").unwrap();
    assert!(source.catalogue(&["tv"]).is_err());
    assert!(source.select("episode").is_err());
    assert!(
        source
            .select("tv")
            .unwrap()
            .catalogue()
            .domains
            .contains(&"episode")
    );
    assert!(Tmdb::new("fixture".into(), Catalogue::new("tv", &["tv"])).is_err());
}

#[test]
fn a_mismatched_store_cannot_establish_a_replication_baseline() {
    install(&[source_tmdb::DEFINITION]);
    let database = Database::start();
    let source = definition("org.themoviedb").unwrap();
    let mut movies =
        PostgresStore::for_catalogue(database.url.as_str(), source.select("movie").unwrap())
            .unwrap();
    let mut television = Tmdb::new("fixture".into(), Tmdb::TELEVISION).unwrap();
    let error = sync(
        &mut television,
        &mut movies,
        SyncOptions::default(),
        100,
        |_, _| {},
    )
    .unwrap_err();
    assert!(error.to_string().contains("Storage scope must match"));
    assert!(
        trakkin_mappings_source::status(&mut movies)
            .unwrap()
            .scopes
            .is_empty()
    );
}
