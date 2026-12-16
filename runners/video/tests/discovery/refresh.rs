use serde_json::json;
use trakkin_mappings_corpus::testing::Repository;
use trakkin_mappings_source::{
    storage::rebuild_native,
    testing::{Database, publish_source},
};

use super::{initialize_collection, proposals, publish_catalogs};
use crate::RUNNER;

#[test]
fn identifier_refresh_reconsiders_both_link_buckets_and_matches_rebuild() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    initialize_collection(&fixture);
    publish_catalogs(url);
    let cli = RUNNER.cli(url);
    cli(&[
        "corpus",
        "index",
        "--corpus",
        fixture.root().to_str().unwrap(),
    ]);
    let propose = || cli(&["discovery", "propose"]);
    let original = propose();
    assert_eq!(original["identifiers_rebuilt"], true);
    assert_eq!(original["rules"]["identifier"]["candidates"], 2);
    for (id, n) in [("tt0000011", 1), ("tt0000009", 2)] {
        publish_source(
            url,
            "org.themoviedb",
            &["movie"],
            &[(
                "movie:8",
                json!({"id":8,"title":"Rivage lointain","imdb_id":id}),
                json!({}),
            )],
        );
        let incremental = propose();
        assert_eq!(incremental["identifiers_rebuilt"], false);
        assert_eq!(incremental["identifier_pairs_refreshed"], n - 1);
        assert_eq!(incremental["rules"]["identifier"]["candidates"], n);
        let queued = proposals::versions(url);
        rebuild_native(url, "org.themoviedb").unwrap();
        let full = propose();
        assert_eq!(full["identifiers_rebuilt"], true);
        assert_eq!(full["rules"]["identifier"]["candidates"], n);
        assert_eq!(incremental["digest"], full["digest"]);
        assert_eq!(queued, proposals::versions(url));
    }
}
