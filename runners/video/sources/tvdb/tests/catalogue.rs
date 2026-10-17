use source_tvdb::Tvdb;
use trakkin_mappings_source::registry::{Catalogue, definition, install};

#[test]
fn series_opens_only_the_complete_hierarchy() {
    install(&[source_tvdb::DEFINITION]);
    let source = definition("com.thetvdb").unwrap();
    assert!(source.catalogue(&["series"]).is_err());
    assert!(source.select("episode").is_err());
    assert!(
        source
            .select("series")
            .unwrap()
            .catalogue()
            .domains
            .contains(&"episode")
    );
    assert!(
        Tvdb::new(
            "fixture".into(),
            None,
            Catalogue::new("series", &["series"])
        )
        .is_err()
    );
}
