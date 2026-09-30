mod collection;
mod server;

use serde_json::json;
use trakkin_mappings_corpus::testing::Repository;
use trakkin_mappings_source::testing::publish_source;

const SOURCE: &str = "a://one => b://one\n";
const SHARD: &str = "mappings/a+b/ab/c.trk";

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn initialize_collection(fixture: &Repository) {
    fixture.write(SHARD, SOURCE);
    fixture.write(
        "manifest.toml",
        r#"version = 1
instance = "fixture"
licenses = ["CC0-1.0"]
classes = ["video"]
[namespaces]
a = {}
b = {}
[namespaces."co.anilist".references]
'media/[0-9]+' = { episode = ["episode"] }

[namespaces."org.themoviedb".references]
'movie/[0-9]+' = {}

[namespaces."net.anidb".references]
'anime/[0-9]+' = { episode = ["episode"] }
"#,
    );
    fixture.commit();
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
            "net.anidb",
            "anime",
            "anime:2",
            json!({
                "id": 2,
                "title": "Different spelling",
                "enddate": "2025-01-08",
                "episodecount": 2,
                "episodes": [
                    {"id": 1, "episode_type": "regular", "number": 1},
                    {"id": 2, "episode_type": "regular", "number": 2}
                ],
                "resources": {"2": [["2"]]}
            }),
        ),
        (
            "co.anilist",
            "media",
            "media:3",
            json!({
                "id": 3,
                "type": "ANIME",
                "status": "FINISHED",
                "episodes": 1,
                "title": {"native": "遠い海岸の物語"},
                "startDate": {"year": 2025, "month": 3, "day": 1}
            }),
        ),
        (
            "net.anidb",
            "anime",
            "anime:9",
            json!({
                "id": 9,
                "title": "Distant Shore",
                "enddate": "2025-01-01",
                "episodecount": 1,
                "episodes": [{"id": 10, "episode_type": "regular", "number": 1}],
                "resources": {"44": [["8", "movie"]]}
            }),
        ),
        (
            "org.themoviedb",
            "movie",
            "movie:8",
            json!({"id": 8, "title": "Rivage lointain"}),
        ),
        (
            "org.themoviedb",
            "movie",
            "movie:10",
            json!({
                "id": 10,
                "original_title": "遠い海岸の物語",
                "release_date": "2025-03-01",
                "genres": [{"id": 16}]
            }),
        ),
    ] {
        publish_source(url, source, &[kind], &[(key, payload, json!({}))]);
    }
}
