use serde_json::{Value, json};
use trakkin_mappings_source::{
    projection::{DimensionRole, Observation, State, Title, TitleKind, selector},
    registry::install,
    testing::record,
};

#[test]
fn projects_wrapped_metadata_but_does_not_read_tombstone_payloads() {
    install(&[source_tvdb::DEFINITION]);
    let native = "com.thetvdb://series/4".parse().unwrap();
    let mut raw = record(
        "series:4",
        json!({
            "id": 99,
            "series": {
                "id": 4,
                "name": "Original title",
                "image": "https://artworks.thetvdb.com/banners/series/4/poster.jpg",
                "aliases": [{"name": "Other title"}, {"name": "Original title"}],
                "status": {"name": "Ended"},
                "firstAired": "2020-02-01",
                "remoteIds": [{"sourceName": "IMDB", "id": "tt0000123"}, {"sourceName":"IMDB","id":"tt12"}, {"sourceName":"TheMovieDB.com","id":"31460"}],
            }
        }),
    );
    let present = Observation::project(&native, &raw).unwrap();
    assert_eq!(
        present.titles,
        [
            Title {
                kind: TitleKind::Native,
                text: "Original title"
            },
            Title {
                kind: TitleKind::Alias,
                text: "Other title"
            },
        ]
    );
    assert_eq!(
        present.source_url.as_deref(),
        Some("https://thetvdb.com/dereferrer/series/4")
    );
    assert_eq!(present.status, Some("Ended"));
    assert_eq!(present.year, Some(2020));
    assert_eq!(
        present.image_url.as_deref(),
        Some("https://artworks.thetvdb.com/banners/series/4/poster.jpg")
    );
    assert_eq!(
        present
            .links
            .iter()
            .map(|link| link.reference.as_str())
            .collect::<Vec<_>>(),
        ["com.imdb://title/tt0000123", "org.themoviedb://tv/31460"]
    );
    assert_eq!(
        selector(&native, "episode").unwrap().dimensions,
        [
            ("order", DimensionRole::View),
            ("season", DimensionRole::Segment),
            ("episode", DimensionRole::Ordinal),
        ]
    );
    assert!(selector(&native, "chapter").is_none());
    raw.payload = Value::Null;
    raw.deleted = true;
    let deleted = Observation::project(&native, &raw).unwrap();
    assert_eq!(deleted.state, State::Deleted);
    assert!(deleted.targets.is_empty());
    assert!(deleted.image_url.is_none());
    assert!(deleted.source_url.is_none());
}
