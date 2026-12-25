use serde_json::json;
use trakkin_mappings_corpus::testing::Repository;
use trakkin_mappings_source::{
    registry::install,
    testing::{Database, publish_source},
};

use crate::RUNNER;

const MANIFEST: &str = r#"version = 1
instance = "fixture"
licenses = ["CC0-1.0"]
classes = ["print"]

[namespaces."co.anilist".references]
'media/[0-9]+' = { chapter = ["chapter"], volume = ["volume"] }

[namespaces."net.myanimelist".references]
'manga/[0-9]+' = { chapter = ["chapter"], volume = ["volume"] }
"#;

#[test]
fn discovery_maps_works_volumes_and_chapters() {
    install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    let corpus = Repository::init();
    corpus.write("manifest.toml", MANIFEST);
    corpus.commit();
    let directory = corpus.root().to_str().unwrap();

    for (source, kind, key, payload) in [
        (
            "co.anilist",
            "media",
            "media:1",
            json!({
                "id": 1,
                "idMal": 2,
                "type": "MANGA",
                "format": "MANGA",
                "status": "FINISHED",
                "chapters": 12,
                "volumes": 2,
                "title": {"romaji": "Hajimari", "native": "はじまり"},
                "startDate": {"year": 2020, "month": 1, "day": 1}
            }),
        ),
        (
            "net.myanimelist",
            "manga",
            "manga:2",
            json!({
                "mal_id": 2,
                "type": "Manga",
                "status": "Finished",
                "chapters": 12,
                "volumes": 2,
                "title": "Hajimari",
                "title_japanese": "はじまり",
                "published": {"from": "2020-01-01T00:00:00+00:00"}
            }),
        ),
    ] {
        publish_source(url, source, &[kind], &[(key, payload, json!({}))]);
    }

    let cli = RUNNER.cli(url);
    let commit = || cli(&["discovery", "commit", "--corpus", directory]);
    let committed = commit();
    assert_eq!(committed["added"], 3, "{committed}");
    assert_eq!(
        corpus.git.head("refs/heads/main").unwrap().as_str(),
        committed["commit"]
    );
    let rerun = commit();
    assert_eq!(rerun["kept"], 3, "{rerun}");
    assert!(rerun["commit"].is_null());

    cli(&["corpus", "index", "--corpus", directory]);
    let judged = format!("{}/discovery/audit.toml", RUNNER.directory);
    let preview = cli(&["discovery", "preview", "--audit", &judged]);
    assert_eq!(preview["kept"], 3, "{preview}");
    assert_eq!(preview["sample"]["found"].as_array().unwrap().len(), 3);
}
