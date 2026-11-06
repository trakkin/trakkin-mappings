use serde_json::json;
use trakkin_mappings_source::{
    projection::Observation, registry::install, storage::Record, testing::record,
};

#[test]
fn source_pages_use_the_media_id_instead_of_the_supplied_link() {
    let reference = "co.anilist://media/4".parse().unwrap();
    for (sources, kind) in [
        (&[source_anilist::ANIME], "anime"),
        (&[source_anilist::MANGA], "manga"),
    ] {
        install(sources);
        let raw = record(
            "media:4",
            json!({"id": 4, "type": kind.to_uppercase(), "siteUrl": "https://example.invalid"}),
        );
        let page = Observation::project(&reference, &raw).unwrap().source_url;
        assert_eq!(page, Some(format!("https://anilist.co/{kind}/4")));
    }
}

#[test]
fn covers_use_the_largest_available_https_image() {
    install(&[source_anilist::ANIME]);
    let reference = "co.anilist://media/4".parse().unwrap();
    let large = "https://s4.anilist.co/large.jpg";
    let extra = "https://s4.anilist.co/extra.jpg";
    let mut raw = record(
        "media:4",
        json!({"id": 4, "type": "ANIME", "coverImage": {"extraLarge": extra, "large": large}}),
    );
    let cover = |raw: &Record| Observation::project(&reference, raw).unwrap().poster_url;
    assert_eq!(cover(&raw).as_deref(), Some(extra));
    raw.payload["coverImage"]["extraLarge"] = json!("http://s4.anilist.co/extra.jpg");
    assert_eq!(cover(&raw).as_deref(), Some(large));
    raw.payload["coverImage"]["large"] = json!("data:image/png;base64,AAAA");
    assert!(cover(&raw).is_none());
}
