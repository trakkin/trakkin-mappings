use serde_json::{Value, json};
use trakkin_mappings_source::{projection::Observation, registry::install, testing::record};

#[test]
fn only_entries_link_to_their_page() {
    install(&[source_tmdb::DEFINITION]);
    for (key, url) in [
        ("movie:4", Some("https://www.themoviedb.org/movie/4")),
        ("tv:4", Some("https://www.themoviedb.org/tv/4")),
        ("season:4", None),
    ] {
        let native = source_tmdb::DEFINITION.reference_for_key(key).unwrap();
        let raw = record(key, json!({"id":4}));
        let observation = Observation::project(&native, &raw).unwrap();
        assert_eq!(observation.source_url.as_deref(), url);
    }
}

#[test]
fn poster_paths_cannot_override_the_cdn_or_size() {
    install(&[source_tmdb::DEFINITION]);
    let native = "org.themoviedb://movie/4".parse().unwrap();
    let mut raw = record("movie:4", json!({"id":4,"poster_path":"/poster.jpg"}));
    assert_eq!(
        Observation::project(&native, &raw)
            .unwrap()
            .image_url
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
                .image_url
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
