use std::collections::BTreeMap;

use serde_json::json;
use trakkin_mappings_source::{
    projection::structure,
    registry::install,
    storage::{Batch, Commit, PostgresStore, Update, with_observations},
    testing::{Database, publish},
};

#[test]
fn show_structures_skip_a_listed_season_that_is_stored_as_absent() {
    install(&[source_tmdb::DEFINITION]);
    let database = Database::start();
    let url = database.url.as_str();
    let mut store =
        PostgresStore::connect(url, "org.themoviedb", &["tv", "season", "episode"]).unwrap();
    store.begin().unwrap();
    publish(
        &mut store,
        &[
            (
                "tv:1",
                json!({"id":1,"seasons":[
                    {"id":10,"season_number":1,"episode_count":1},
                    {"id":20,"season_number":2,"episode_count":9},
                    {"id":30,"season_number":3,"episode_count":1}]}),
                json!({}),
            ),
            (
                "season:10",
                json!({"id":10,"season_number":1,"episodes":[{"id":100,"season_number":1,"episode_number":1}]}),
                json!({"parent":"tv:1"}),
            ),
            (
                "season:30",
                json!({"id":30,"season_number":3,"episodes":[{"id":300,"season_number":3,"episode_number":1}]}),
                json!({"parent":"tv:1"}),
            ),
        ],
    );
    store
        .commit(Commit {
            state: &json!({}),
            batch: &Batch {
                updates: BTreeMap::from([(
                    "season:20".to_string(),
                    Update::deletion(
                        &json!({"reason":"not_found"}),
                        json!({"parent":"tv:1","address":"season:1/2"}),
                    )
                    .unwrap(),
                )]),
            },
            seen: &[],
            run_id: "structure-fixture",
        })
        .unwrap();
    let root = "org.themoviedb://tv/1".parse().unwrap();
    for (target, expected) in [
        ("season", vec!["10", "20", "30"]),
        ("episode", vec!["100", "300"]),
    ] {
        let target = target.parse().unwrap();
        let structure = with_observations(url, |reader| structure(reader, &root, &target)).unwrap();
        let units: Vec<_> = structure
            .units
            .iter()
            .map(|unit| {
                unit.reference
                    .as_ref()
                    .unwrap()
                    .as_str()
                    .rsplit('/')
                    .next()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(units, expected, "{target}");
    }
}
