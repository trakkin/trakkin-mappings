mod collection;
mod proposals;
mod publication;
mod refresh;
mod review;
mod scale;
mod server;

use std::path::Path;

use serde_json::json;
use trakkin_mappings_corpus::testing::Repository;
use trakkin_mappings_discovery::proposals::{Proposal, Queue, Store};
use trakkin_mappings_source::testing::publish_source;

use crate::RUNNER;

const SOURCE: &str = "a://one => b://one\n";
const SHARD: &str = "mappings/a+b/ab/c.trk";

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn rules() -> &'static Path {
    Path::new(RUNNER.directory)
}

async fn suggestions(store: &Store, revision: &str, queue: &Queue<'_>) -> Vec<Proposal> {
    let page = store.pairs(revision, queue, 0, 100).await.unwrap().unwrap();
    page.pairs
        .into_iter()
        .flat_map(|pair| pair.proposals)
        .collect()
}

fn initialize_collection(fixture: &Repository) -> String {
    fixture.write(SHARD, SOURCE);
    fixture.write(
        "manifest.toml",
        r#"version = 1
instance = "fixture"
licenses = ["CC0-1.0"]
classes = ["video", "print"]
[namespaces]
a = {}
b = {}
[namespaces."co.anilist".references]
'media/[0-9]+' = { episode = ["episode"], chapter = ["chapter"], volume = ["volume"] }

[namespaces."net.myanimelist".references]
'anime/[0-9]+' = { episode = ["episode"] }
'manga/[0-9]+' = { chapter = ["chapter"], volume = ["volume"] }

[namespaces."org.themoviedb".references]
'(movie|episode)/[0-9]+' = {}
'tv/[0-9]+' = { season = ["season"], episode = ["season", "episode"] }
'season/[0-9]+' = { episode = ["season", "episode"] }
'episode_group/[0-9A-Za-z]+' = { episode = ["group", "episode"] }

[namespaces."com.thetvdb".references]
'(movie|season|episode)/[0-9]+' = {}
'series/[0-9]+' = { season = ["order", "season"], episode = ["order", "season", "episode"] }
"#,
    );
    fixture.commit().to_string()
}

fn publish_catalogs(url: &str) {
    for (source, kind, key, payload) in [
        (
            "co.anilist",
            "media",
            "media:1",
            json!({
                "id": 1,
                "idMal": 2,
                "type": "ANIME",
                "status": "FINISHED",
                "episodes": 2,
                "title": {"english": "First Run", "native": "ファースト・ラン"},
                "startDate": {"year": 2025, "month": 1, "day": 1},
                "duration": 24
            }),
        ),
        (
            "net.myanimelist",
            "anime",
            "anime:2",
            json!({
                "mal_id": 2,
                "episodes": 2,
                "status": "Finished Airing",
                "title": "Different spelling"
            }),
        ),
        (
            "com.thetvdb",
            "series",
            "series:3",
            json!({
                "series": {
                    "id": 3,
                    "name": "ファースト・ラン",
                    "firstAired": "2025-01-01",
                    "seasonTypes": [{"id": 1, "type": "native"}]
                },
                "episode_orders": {
                    "native": [
                        {"id": 4, "seasonNumber": 1, "number": 1},
                        {"id": 5, "seasonNumber": 2, "number": 1}
                    ]
                },
                "episode_order_complete": {"native": true}
            }),
        ),
        (
            "com.thetvdb",
            "movie",
            "movie:9",
            json!({
                "id": 9,
                "name": "Distant Shore",
                "remoteIds": [{"sourceName": "IMDB", "id": "tt0000009"}]
            }),
        ),
        (
            "org.themoviedb",
            "movie",
            "movie:8",
            json!({"id": 8, "title": "Rivage lointain", "imdb_id": "tt0000009"}),
        ),
    ] {
        publish_source(url, source, &[kind], &[(key, payload, json!({}))]);
    }
    let show = json!({
        "id": 4,
        "name": "First Run",
        "original_name": "ファースト・ラン",
        "first_air_date": "2025-01-01",
        "seasons": [{"id": 5, "season_number": 1, "episode_count": 2}]
    });
    let season = json!({
        "id": 5,
        "season_number": 1,
        "episodes": [
            {"id": 6, "season_number": 1, "episode_number": 1, "air_date": "2025-01-01"},
            {"id": 7, "season_number": 1, "episode_number": 2, "air_date": "2025-01-08"}
        ]
    });
    publish_source(
        url,
        "org.themoviedb",
        &["tv", "season"],
        &[
            ("tv:4", show, json!({})),
            ("season:5", season, json!({"parent": "tv:4"})),
        ],
    );
}
