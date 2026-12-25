use serde_json::json;
use trakkin_mappings_source::{
    projection::{Observation, structural_fingerprint},
    registry::install,
    storage::Record,
    testing::record,
};

#[test]
fn covers_prefer_webp_and_skip_urls_with_credentials() {
    install(&[source_myanimelist::ANIME]);
    let reference = "net.myanimelist://anime/4".parse().unwrap();
    let webp = "https://cdn.myanimelist.net/large.webp";
    let jpg = "https://cdn.myanimelist.net/large.jpg";
    let mut raw = record(
        "anime:4",
        json!({"mal_id": 4, "images": {
            "webp": {"large_image_url": webp},
            "jpg": {"large_image_url": jpg}
        }}),
    );
    let cover = |raw: &Record| Observation::project(&reference, raw).unwrap().image_url;
    assert_eq!(cover(&raw).as_deref(), Some(webp));
    raw.payload["images"]["webp"]["large_image_url"] =
        json!("https://user@cdn.myanimelist.net/large.webp");
    assert_eq!(cover(&raw).as_deref(), Some(jpg));
}

#[test]
fn native_artwork_changes_do_not_affect_structure_hashes() {
    install(&[source_myanimelist::ANIME]);
    let mut raw = record(
        "anime:4",
        json!({"mal_id":4,"status":"Finished Airing","episodes":12}),
    );
    let before = structural_fingerprint("net.myanimelist", &raw).unwrap();
    raw.payload["images"] =
        json!({"webp":{"large_image_url":"https://cdn.myanimelist.net/large.webp"}});
    assert_eq!(
        before,
        structural_fingerprint("net.myanimelist", &raw).unwrap()
    );
    raw.payload["episodes"] = json!(13);
    assert_ne!(
        before,
        structural_fingerprint("net.myanimelist", &raw).unwrap()
    );
}

#[test]
fn anime_episodes_and_relationships() {
    install(&[source_myanimelist::ANIME]);
    let native = "net.myanimelist://anime/4".parse().unwrap();
    let raw = record(
        "anime:4",
        json!({"mal_id":4,"status":"Finished Airing","episodes":13,
        "relations":[{"relation":"Adaptation","entry":[{"mal_id":5,"type":"manga"}]},
            {"relation":"Sequel","entry":[{"mal_id":6,"type":"anime"}]}]}),
    );
    let projection = Observation::project(&native, &raw).unwrap();
    assert_eq!(
        projection.source_url.as_deref(),
        Some("https://myanimelist.net/anime/4")
    );
    assert_eq!(projection.relations.len(), 1);
    assert_eq!(
        projection.relations[0].reference.as_str(),
        "net.myanimelist://anime/6"
    );
    assert_eq!(projection.counts["episode"], 13);
}

#[test]
fn entries_myanimelist_withdrew_take_no_part_in_matching() {
    install(&[source_myanimelist::ANIME]);
    let reference = "net.myanimelist://anime/4".parse().unwrap();
    for (status, matched) in [
        ("active", true),
        ("unapproved", true),
        ("denied", false),
        ("deleted", false),
    ] {
        let raw = record(
            "anime:4",
            json!({"mal_id":4,"title":"Title","catalogue_status":status}),
        );
        let projection = Observation::project(&reference, &raw).unwrap();
        assert_eq!(projection.title_texts(), ["Title"]);
        assert_eq!(
            projection.item(&raw).unwrap().is_some(),
            matched,
            "{status}"
        );
    }
}

#[test]
fn manga_counts_and_relationships() {
    install(&[source_myanimelist::MANGA]);
    let native = "net.myanimelist://manga/4".parse().unwrap();
    let raw = record(
        "manga:4",
        json!({"mal_id":4,"type":"Light Novel","status":"Finished Publishing","chapters":13,"volumes":2,
        "relations":[{"relation":"Adaptation","entry":[{"mal_id":5,"type":"anime"}]},
            {"relation":"Sequel","entry":[{"mal_id":6,"type":"manga"}]}]}),
    );
    let projection = Observation::project(&native, &raw).unwrap();
    assert_eq!(
        projection.source_url.as_deref(),
        Some("https://myanimelist.net/manga/4")
    );
    assert_eq!(projection.relations.len(), 1);
    assert_eq!(
        projection.relations[0].reference.as_str(),
        "net.myanimelist://manga/6"
    );
    assert_eq!(projection.counts["chapter"], 13);
    assert_eq!(projection.counts["volume"], 2);
    assert_eq!(projection.facts["tags"], json!(["prose"]));
}
