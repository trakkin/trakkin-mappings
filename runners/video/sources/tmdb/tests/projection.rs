use serde_json::{Value, json};
use trakkin_mappings_source::{projection::Observation, registry::install, testing::record};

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
