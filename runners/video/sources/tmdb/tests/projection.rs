use serde_json::{Value, json};
use trakkin_mappings_source::{
    projection::Observation, registry::install, storage::Record, testing::record,
};

#[test]
fn source_pages_use_show_coordinates_for_children() {
    let source = &source_tmdb::DEFINITION;
    install(&[source_tmdb::DEFINITION]);
    for (key, payload, path) in [
        ("movie:4", json!({"id":4}), "movie/4"),
        ("tv:4", json!({"id":4}), "tv/4"),
        (
            "season:7",
            json!({"id":7,"season_number":0}),
            "tv/4/season/0",
        ),
        (
            "episode:10",
            json!({"id":10,"season_number":2,"episode_number":3}),
            "tv/4/season/2/episode/3",
        ),
        (
            "episode_group:abc",
            json!({"id":"abc"}),
            "tv/4/episode_group/abc",
        ),
    ] {
        let native = source.reference_for_key(key).unwrap();
        let mut raw = record(key, payload);
        if !matches!(key, "movie:4" | "tv:4") {
            raw.metadata["parent"] = json!("tv:4");
        }
        let obs = Observation::project(&native, &raw).unwrap();
        assert_eq!(
            obs.source_url,
            Some(format!("https://www.themoviedb.org/{path}"))
        );
    }
}

#[test]
fn episode_links_require_a_consistent_show_and_both_numbers() {
    install(&[source_tmdb::DEFINITION]);
    let native = "org.themoviedb://episode/10".parse().unwrap();
    let mut raw = record(
        "episode:10",
        json!({"id":10,"season_number":0,"episode_number":1}),
    );
    let link = |record: &Record| Observation::project(&native, record).unwrap().source_url;
    assert_eq!(link(&raw), None);
    raw.payload["show_id"] = json!(4);
    assert_eq!(
        link(&raw).as_deref(),
        Some("https://www.themoviedb.org/tv/4/season/0/episode/1")
    );
    for parent in ["tv:5", "movie:4", "tv:not-an-id"] {
        raw.metadata["parent"] = json!(parent);
        assert_eq!(link(&raw), None);
    }
    raw.metadata["parent"] = json!("tv:4");
    raw.payload["show_id"] = json!(-1);
    assert_eq!(link(&raw), None);
    raw.payload["show_id"] = json!(4);
    raw.payload["episode_number"] = Value::Null;
    assert_eq!(link(&raw), None);
}

#[test]
fn poster_paths_cannot_override_the_cdn_or_size() {
    install(&[source_tmdb::DEFINITION]);
    let native = "org.themoviedb://movie/4".parse().unwrap();
    let mut raw = record("movie:4", json!({"id":4,"poster_path":"/poster.jpg"}));
    assert_eq!(
        Observation::project(&native, &raw)
            .unwrap()
            .poster_url
            .as_deref(),
        Some("https://image.tmdb.org/t/p/w500/poster.jpg")
    );
    for path in [
        json!("https://example.invalid/poster.jpg"),
        json!("//example.invalid/poster.jpg"),
        json!("/../poster.jpg"),
        json!("/%2e%2e"),
        json!("/poster.jpg?query=1"),
        json!("/"),
        Value::Null,
    ] {
        raw.payload["poster_path"] = path;
        assert!(
            Observation::project(&native, &raw)
                .unwrap()
                .poster_url
                .is_none()
        );
    }
}

#[test]
fn imdb_ids_in_either_field_become_title_links() {
    install(&[source_tmdb::DEFINITION]);
    let native = "org.themoviedb://movie/4".parse().unwrap();
    for (source_field, payload) in [
        ("imdb_id", json!({"id":4,"imdb_id":"tt0000123"})),
        (
            "external_ids.imdb_id",
            json!({"id":4,"external_ids":{"imdb_id":"tt0000123"}}),
        ),
    ] {
        let raw = record("movie:4", payload);
        let observation = Observation::project(&native, &raw).unwrap();
        assert_eq!(observation.links.len(), 1);
        assert_eq!(
            observation.links[0].reference.as_str(),
            "com.imdb://title/tt0000123"
        );
        assert_eq!(observation.links[0].field, source_field);
    }
}

#[test]
fn known_genres_state_whether_a_work_is_animated() {
    install(&[source_tmdb::DEFINITION]);
    let native = "org.themoviedb://movie/4".parse().unwrap();
    let tags = |payload| {
        let raw = record("movie:4", payload);
        Observation::project(&native, &raw)
            .unwrap()
            .facts
            .get("tags")
            .cloned()
    };
    assert_eq!(
        tags(json!({"id":4,"genres":[{"id":16,"name":"Animation"}]})),
        Some(json!(["animation"]))
    );
    assert_eq!(
        tags(json!({"id":4,"genres":[{"id":18,"name":"Drama"}]})),
        Some(json!([]))
    );
    assert_eq!(tags(json!({"id":4})), None);
}
