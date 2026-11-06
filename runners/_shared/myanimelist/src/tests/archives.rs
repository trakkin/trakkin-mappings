use serde_json::{Value, json};
use trakkin_mappings_source::{
    Discovery, Mode, Source, SyncOptions,
    storage::PostgresStore,
    sync,
    testing::{self, FetchPayloads, reply},
};

use super::fixtures::{
    ANIME_IDS, archive, batch, catalogue, discover_inventory, inventory, inventory_store, provider,
    requests,
};
use crate::Media;

#[test]
fn archive_observations_and_bulk_requirements_are_distinct() {
    let (_database, mut storage) = inventory_store(&["anime"]);
    let mut details = batch("anime", &[2, 3, 1]);
    details["data"][1]["full"]["approved"] = json!(false);
    let (endpoint, handle) = testing::server(vec![
        reply(ANIME_IDS, catalogue(&[1, 2], &[3])),
        reply(
            "/anime/denied",
            archive(json!([{"mal_id":4,"title":"Denied"}]), 1, 1, false),
        ),
        reply(
            "/anime/deleted",
            archive(json!([{"mal_id":5,"title":"Deleted"}]), 1, 1, false),
        ),
        reply("/anime/bulk?ids=2%2C3%2C1&", details),
    ]);
    let mut source = provider(&endpoint, Media::Anime);
    let page = discover_inventory(
        &mut source,
        &mut storage,
        "fixture",
        Mode::Full,
        None,
        &Value::Null,
        100,
    )
    .unwrap();
    let find = |key| {
        page.changes
            .iter()
            .find(|change| change.key() == key)
            .unwrap()
    };
    assert!(
        matches!(&find("anime:4").action, Discovery::Observe { payload } if payload["catalogue_status"] == "denied")
    );
    assert!(
        matches!(&find("anime:5").action, Discovery::Observe { payload } if payload["catalogue_status"] == "deleted")
    );
    let keys = ["anime:2", "anime:3", "anime:1"];
    assert!(keys.iter().all(|key| find(*key).task().is_some()));
    let records = source.fetch_payloads(&requests(&keys)).unwrap();
    assert_eq!(
        records
            .iter()
            .map(|record| record.as_ref().unwrap()["catalogue_status"]
                .as_str()
                .unwrap())
            .collect::<Vec<_>>(),
        ["active", "unapproved", "active"]
    );
    assert_eq!(records[1].as_ref().unwrap()["episode_records"], json!([]));
    assert_eq!(source.request_counter().unwrap().used(), 4);
    handle.join().unwrap();
}

#[test]
fn approval_changes_fetch_details_without_updates_and_only_changed_archives_are_saved() {
    for (media, ids, denied, deleted, initial_bulk, changed_bulk) in [
        (
            Media::Anime,
            ANIME_IDS,
            "/anime/denied",
            "/anime/deleted",
            "/anime/bulk?ids=1%2C4%2C6&",
            "/anime/bulk?ids=1%2C4&",
        ),
        (
            Media::Manga,
            "/manga/ids?unapproved=true&include=approved",
            "/manga/denied",
            "/manga/deleted",
            "/manga/bulk?ids=1%2C4%2C6&",
            "/manga/bulk?ids=1%2C4&",
        ),
    ] {
        let domain = media.domain();
        let (_database, mut storage) = inventory_store(&[domain]);
        let denied_archive = |title| {
            archive(
                json!([{"mal_id":2,"title":title,"approved":false}]),
                1,
                1,
                false,
            )
        };
        let deleted_archive = archive(
            json!([{"mal_id":3,"title":"Deleted","approved":false}]),
            1,
            1,
            false,
        );
        let mut initial = batch(domain, &[1, 4, 6]);
        initial["data"][0]["full"]["approved"] = json!(false);
        let (endpoint, handle) = testing::server(vec![
            reply(ids, catalogue(&[4, 6], &[1])),
            reply(denied, denied_archive("Denied")),
            reply(deleted, deleted_archive.clone()),
            reply(initial_bulk, initial),
        ]);
        let saved = |storage: &mut PostgresStore, id: u64| {
            storage.get(&format!("{domain}:{id}")).unwrap().unwrap()
        };
        sync(
            &mut provider(&endpoint, media),
            &mut storage,
            SyncOptions::default(),
            100,
            |_, _| {},
        )
        .unwrap();
        handle.join().unwrap();
        for (id, status) in [
            (1, "unapproved"),
            (2, "denied"),
            (3, "deleted"),
            (4, "active"),
        ] {
            let record = saved(&mut storage, id);
            assert_eq!(record.payload["catalogue_status"], status);
            assert_eq!(record.metadata["catalogue_status"], status);
            assert!(!record.deleted);
        }
        let deleted_revision = saved(&mut storage, 3).revision;
        let (endpoint, handle) = testing::server(vec![
            reply(ids, catalogue(&[4, 6], &[1])),
            reply(denied, denied_archive("Denied")),
            reply(deleted, deleted_archive.clone()),
            reply("updated_at=0", inventory(&[])),
        ]);
        let same = sync(
            &mut provider(&endpoint, media),
            &mut storage,
            SyncOptions::default(),
            101,
            |_, _| {},
        )
        .unwrap();
        assert_eq!(same.report.fetched, 0);
        handle.join().unwrap();

        let mut changed = batch(domain, &[1, 4]);
        changed["data"][1]["full"]["approved"] = json!(false);
        let (endpoint, handle) = testing::server(vec![
            reply(ids, catalogue(&[1, 6], &[4])),
            reply(denied, denied_archive("Revised archive title")),
            reply(deleted, deleted_archive),
            reply("updated_at=0", inventory(&[])),
            reply(changed_bulk, changed),
        ]);
        let report = sync(
            &mut provider(&endpoint, media),
            &mut storage,
            SyncOptions::default(),
            102,
            |_, _| {},
        )
        .unwrap()
        .report;
        assert_eq!(report.fetched, 3);
        assert_eq!(report.requests, 5);
        assert_eq!(
            saved(&mut storage, 1).metadata["catalogue_status"],
            "active"
        );
        assert_eq!(
            saved(&mut storage, 2).payload["title"],
            "Revised archive title"
        );
        assert_eq!(saved(&mut storage, 3).revision, deleted_revision);
        assert_eq!(
            saved(&mut storage, 4).metadata["catalogue_status"],
            "unapproved"
        );
        handle.join().unwrap();
    }
}

#[test]
fn conflicting_archive_is_verified_and_detail_approval_wins_over_inventory() {
    let (_database, mut storage) = inventory_store(&["anime"]);
    let options = SyncOptions::default();
    let archived = archive(json!([{"mal_id":2,"title":"Old denial"}]), 1, 1, false);
    let (endpoint, handle) = testing::server(vec![
        reply(ANIME_IDS, catalogue(&[1], &[])),
        reply("/anime/denied", archived.clone()),
        reply("/anime/deleted", archive(json!([]), 1, 0, false)),
        reply("/anime/bulk?ids=1&", batch("anime", &[1])),
    ]);
    sync(
        &mut provider(&endpoint, Media::Anime),
        &mut storage,
        options,
        100,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert_eq!(
        storage.get("anime:2").unwrap().unwrap().payload["catalogue_status"],
        "denied"
    );

    let (endpoint, handle) = testing::server(vec![
        reply(ANIME_IDS, catalogue(&[1], &[2])),
        reply("/anime/denied", archived),
        reply("/anime/deleted", archive(json!([]), 1, 0, false)),
        reply("updated_at=0", inventory(&[])),
        reply("/anime/bulk?ids=2&", batch("anime", &[2])),
    ]);
    let report = sync(
        &mut provider(&endpoint, Media::Anime),
        &mut storage,
        options,
        101,
        |_, _| {},
    )
    .unwrap()
    .report;
    assert_eq!(report.fetched, 1);
    let record = storage.get("anime:2").unwrap().unwrap();
    assert_eq!(record.payload["title"], "Title 2");
    assert_eq!(record.payload["catalogue_status"], "active");
    assert_eq!(record.metadata["catalogue_status"], "active");
    handle.join().unwrap();
}

#[test]
fn archive_pagination_is_complete_and_rejects_conflicting_or_partial_snapshots() {
    let (_database, mut storage) = inventory_store(&["anime"]);
    let entry = json!({"mal_id":2,"title":"Pending"});
    let (endpoint, handle) = testing::server(vec![
        reply(ANIME_IDS, catalogue(&[1], &[])),
        reply(
            "/anime/denied?page=1&limit=100",
            archive(json!([entry]), 1, 2, true),
        ),
        reply(
            "/anime/denied?page=2&limit=100",
            archive(json!([{"mal_id":3,"title":"Other"}]), 2, 2, false),
        ),
        reply("/anime/deleted", archive(json!([]), 1, 0, false)),
    ]);
    assert_eq!(
        discover_inventory(
            &mut provider(&endpoint, Media::Anime),
            &mut storage,
            "100",
            Mode::Full,
            None,
            &Value::Null,
            100
        )
        .unwrap()
        .changes
        .len(),
        3
    );
    handle.join().unwrap();
    for body in [
        archive(json!([entry, entry]), 1, 2, false),
        archive(json!([entry]), 1, 2, false),
        archive(json!([]), 1, 1, true),
        json!({"data":[entry]}),
    ] {
        let (endpoint, handle) = testing::server(vec![
            reply(ANIME_IDS, catalogue(&[1], &[])),
            reply("/anime/denied", body),
        ]);
        assert!(
            discover_inventory(
                &mut provider(&endpoint, Media::Anime),
                &mut storage,
                "invalid-archive",
                Mode::Full,
                None,
                &Value::Null,
                100
            )
            .is_err()
        );
        handle.join().unwrap();
    }
}
