use serde_json::json;
use trakkin_mappings_corpus::testing::Repository;
use trakkin_mappings_discovery::Report;
use trakkin_mappings_source::{
    storage::{Batch, Commit, PostgresStore, Update, index_native},
    testing::{Database, publish_source},
};

use super::initialize_collection;
use crate::RUNNER;

#[test]
fn publication_continues_past_uncertain_entries() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    let directory = fixture.root();
    initialize_collection(&fixture);
    publish_source(url, "net.myanimelist", &["anime"], &[]);
    for id in 1..=8 {
        let imdb = format!("tt{id:07}");
        publish_source(
            url,
            "org.themoviedb",
            &["movie"],
            &[(
                &format!("movie:{id}"),
                json!({"id": id, "title": "Film", "imdb_id": imdb}),
                json!({}),
            )],
        );
        publish_source(
            url,
            "net.anidb",
            &["anime"],
            &[(
                &format!("anime:{id}"),
                json!({
                    "id": id,
                    "title": "Movie",
                    "enddate": "2025-01-01",
                    "episodecount": 1,
                    "episodes": [{"id": id, "episode_type": "regular", "number": 1}],
                    "resources": {"43": [[imdb]]}
                }),
                json!({}),
            )],
        );
    }
    for (id, title, episodes, listed) in [
        (1, "ファースト・ラン", json!(null), 1),
        (2, "遠い海岸の物語", json!(30), 30),
    ] {
        publish_source(
            url,
            "co.anilist",
            &["media"],
            &[(
                &format!("media:{id}"),
                json!({
                    "id": id,
                    "type": "ANIME",
                    "status": "FINISHED",
                    "episodes": episodes,
                    "title": {"native": title},
                    "startDate": {"year": 2025, "month": 1, "day": 1}
                }),
                json!({}),
            )],
        );
        publish_source(
            url,
            "org.themoviedb",
            &["tv", "season"],
            &[
                (
                    &format!("tv:{id}"),
                    json!({
                        "id": id,
                        "original_name": title,
                        "first_air_date": "2025-01-01",
                        "seasons": [{"id": id, "season_number": 1, "episode_count": listed}]
                    }),
                    json!({}),
                ),
                (
                    &format!("season:{id}"),
                    json!({
                        "id": id,
                        "season_number": 1,
                        "episodes": [{"id": id, "season_number": 1, "episode_number": 1}]
                    }),
                    json!({"parent": format!("tv:{id}")}),
                ),
            ],
        );
    }
    let cli = RUNNER.cli(url);
    let discover = || {
        let report = cli(&[
            "discovery",
            "commit",
            "--corpus",
            directory.to_str().unwrap(),
        ]);
        serde_json::from_value::<Report>(report).unwrap()
    };
    let first = discover();
    assert_eq!(first.unavailable, 1);
    assert!(first.commit.is_some());

    let mut store = PostgresStore::connect(url, "net.anidb", &["anime"]).unwrap();
    store.begin().unwrap();
    store
        .commit(Commit {
            state: &json!({}),
            seen: &[],
            run_id: "deletion",
            batch: &Batch {
                updates: std::collections::BTreeMap::from([(
                    "anime:1".into(),
                    Update::deletion(&json!({"id": 1}), json!({})).unwrap(),
                )]),
            },
        })
        .unwrap();
    store.finish().unwrap();
    index_native(url, "net.anidb").unwrap();
    let routine = discover();
    assert_eq!(routine.withdraw, 1);
    assert!(routine.commit.is_some());
}
