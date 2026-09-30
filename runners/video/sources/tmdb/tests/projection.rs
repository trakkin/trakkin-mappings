use serde_json::{Value, json};
use trakkin_mappings_source::{projection::Observation, registry::install, testing::record};

#[test]
fn source_pages_link_to_the_movie() {
    let source = &source_tmdb::DEFINITION;
    install(&[source_tmdb::DEFINITION]);
    let native = source.reference_for_key("movie:4").unwrap();
    let raw = record("movie:4", json!({"id":4}));
    let obs = Observation::project(&native, &raw).unwrap();
    assert_eq!(
        obs.source_url.as_deref(),
        Some("https://www.themoviedb.org/movie/4")
    );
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
