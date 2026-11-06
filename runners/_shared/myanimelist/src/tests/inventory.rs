use serde_json::{Value, json};
use trakkin_mappings_source::{
    Discovered, Discovery, Mode, Resume, Source, SyncOptions,
    storage::PostgresStore,
    sync,
    testing::{self, Database, fetch, read_request, reply, write_reply},
};

use super::fixtures::{
    ANIME_IDS, archive, batch, catalogue, catalogue_replies, detail_request, discover_inventory,
    inventory, inventory_store, missing_detail, missing_in_batch, provider, remember, server,
};
use crate::Media;

#[test]
fn server_key_authentication_fetches_full_records_and_staggers_refreshes() {
    let (_database, mut storage) = inventory_store(&["anime"]);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let mut anime_record = batch("anime", &[1]);
    anime_record["data"][0]["full"]["approved"] = json!(true);
    anime_record["data"][0]["full"]["external"] =
        json!([{"name":"AniList","url":"https://anilist.co/anime/1"}]);
    anime_record["data"][0]["full"]["score"] = json!(9);
    anime_record["data"][0]["full"]["images"] =
        json!({"jpg":{"image_url":"https://example.test/image.jpg"}});
    let handle = std::thread::spawn(move || {
        for response in catalogue_replies(vec![
            reply(ANIME_IDS, catalogue(&[1], &[])),
            reply("/anime/bulk?ids=1&include=full%2Cepisodes", anime_record),
        ]) {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&mut stream);
            assert!(request.contains("x-server-key: fixture-server-key\r\n"));
            assert!(!request.contains("x-mal-client-id"));
            assert!(request.contains(response.expected), "{request}");
            write_reply(&mut stream, response, "0");
        }
    });
    let mut source = provider(&endpoint, Media::Anime);
    let anime = discover_inventory(
        &mut source,
        &mut storage,
        "100",
        Mode::Full,
        None,
        &Value::Null,
        100,
    )
    .unwrap();
    assert!(anime.changes[0].key() == "anime:1");
    let payload = fetch(&mut source, "anime:1").unwrap().unwrap();
    assert_eq!(payload["episodes"], 12);
    assert_eq!(payload["episode_records"], json!([]));
    assert_eq!(payload["approved"], true);
    assert_eq!(payload["external"][0]["url"], "https://anilist.co/anime/1");
    assert!(payload.get("score").is_none());
    assert_eq!(
        payload["images"]["jpg"]["image_url"],
        "https://example.test/image.jpg"
    );
    assert!(anime.next.is_none());
    let first = source
        .refresh_policy("anime")
        .deadline("anime:1", 100)
        .unwrap();
    let second = source
        .refresh_policy("anime")
        .deadline("anime:2", 100)
        .unwrap();
    assert!(
        source
            .record_metadata("anime:1", &json!({}))
            .unwrap()
            .get("refresh_after")
            .is_none()
    );
    assert_ne!(first, second);
    assert!((101..=100 + 30 * 86400).contains(&first));
    assert!((101..=100 + 30 * 86400).contains(&second));
    assert_eq!(
        source.record_metadata("anime:1", &json!({})).unwrap()["provider"],
        "tenrai"
    );
    assert_eq!(source.resume(Mode::Full), Resume::Cursor);
    handle.join().unwrap();
}

#[test]
fn incremental_discovery_combines_inventory_updates_and_due_refreshes() {
    let (_database, mut storage) = inventory_store(&["anime"]);
    let (endpoint, handle) = server(vec![
        reply(ANIME_IDS, catalogue(&[1], &[])),
        reply("/anime/bulk?ids=1&", batch("anime", &[1])),
        reply(ANIME_IDS, catalogue(&[1], &[])),
        reply("updated_at=395200", inventory(&[])),
        reply(ANIME_IDS, catalogue(&[1, 2], &[])),
        reply("updated_at=495200", inventory(&[1])),
        reply(ANIME_IDS, catalogue(&[1], &[])),
        reply("updated_at=595200", inventory(&[])),
    ]);
    let mut source = provider(&endpoint, Media::Anime);
    discover_inventory(
        &mut source,
        &mut storage,
        "1000000",
        Mode::Full,
        None,
        &Value::Null,
        1_000_000,
    )
    .unwrap();
    let record = fetch(&mut source, "anime:1").unwrap().unwrap();
    remember(
        &mut storage,
        "anime:1",
        &record,
        json!({"catalogue_status":"active","refresh_after":1_100_001}),
    );
    assert!(
        discover_inventory(
            &mut source,
            &mut storage,
            "1100000",
            Mode::Incremental,
            Some(1_000_000),
            &Value::Null,
            1_100_000
        )
        .unwrap()
        .changes
        .is_empty()
    );
    let page = discover_inventory(
        &mut source,
        &mut storage,
        "1200000",
        Mode::Incremental,
        Some(1_100_000),
        &Value::Null,
        1_200_000,
    )
    .unwrap();
    assert_eq!(
        page.changes.iter().map(Discovered::key).collect::<Vec<_>>(),
        ["anime:1", "anime:2"]
    );
    remember(
        &mut storage,
        "anime:1",
        &record,
        json!({"catalogue_status":"active","refresh_after":1_200_000}),
    );
    let page = discover_inventory(
        &mut source,
        &mut storage,
        "1300000",
        Mode::Incremental,
        Some(1_200_000),
        &Value::Null,
        1_300_000,
    )
    .unwrap();
    assert_eq!(
        page.changes.iter().map(Discovered::key).collect::<Vec<_>>(),
        ["anime:1"]
    );
    handle.join().unwrap();
}

#[test]
fn worklist_snapshots_resume_without_requerying_mutable_inventory() {
    let database = Database::start();
    let mut storage =
        PostgresStore::connect(database.url.as_str(), "net.myanimelist", &["anime"]).unwrap();
    storage.begin().unwrap();
    let identifiers: Vec<_> = (1..=1000).collect();
    let (endpoint, handle) = testing::server(vec![
        reply(ANIME_IDS, catalogue(&identifiers, &[])),
        reply("/anime/denied", archive(json!([]), 1, 0, false)),
        reply(
            "/anime/deleted",
            archive(json!([{"mal_id":99999,"title":"Archived"}]), 1, 1, false),
        ),
    ]);
    let mut source = provider(&endpoint, Media::Anime);
    let first = discover_inventory(
        &mut source,
        &mut storage,
        "fixture",
        Mode::Full,
        None,
        &Value::Null,
        100,
    )
    .unwrap();
    let mut changes = first.changes;
    let mut cursor = first.next.expect("inventory spans multiple pages");
    handle.join().unwrap();
    drop(storage);
    let mut storage =
        PostgresStore::connect(database.url.as_str(), "net.myanimelist", &["anime"]).unwrap();
    storage.begin().unwrap();
    let mut reopened = provider("http://127.0.0.1:1", Media::Anime);
    loop {
        let page = discover_inventory(
            &mut reopened,
            &mut storage,
            "fixture",
            Mode::Full,
            None,
            &cursor,
            100,
        )
        .unwrap();
        changes.extend(page.changes);
        let Some(next) = page.next else { break };
        cursor = next;
    }
    assert_eq!(reopened.request_counter().unwrap().used(), 0);
    let mut keys = changes.iter().map(Discovered::key).collect::<Vec<_>>();
    keys.sort_unstable();
    let mut expected = identifiers
        .iter()
        .chain([&99999])
        .map(|id| format!("anime:{id}"))
        .collect::<Vec<_>>();
    expected.sort_unstable();
    assert_eq!(keys, expected);
    let archived = changes
        .iter()
        .find(|change| change.key() == "anime:99999")
        .unwrap();
    let Discovery::Observe { payload } = &archived.action else {
        panic!("Expected saved archived observation")
    };
    assert_eq!(payload["catalogue_status"], "deleted");
}

#[test]
fn incomplete_duplicate_invalid_and_empty_inventories_fail_closed() {
    let (_database, mut storage) = inventory_store(&["anime"]);
    for body in [
        json!({"total":2,"data":[{"mal_id":1,"approved":true}]}),
        json!({"total":1,"data":[1]}),
        json!({"total":1,"data":[{"mal_id":1}]}),
        json!({"total":1,"data":[{"mal_id":1,"approved":"true"}]}),
        catalogue(&[1], &[1]),
        catalogue(&[0], &[]),
        catalogue(&[], &[]),
        catalogue(&[], &[1]),
    ] {
        let (endpoint, handle) = testing::server(vec![reply(ANIME_IDS, body)]);
        assert!(
            discover_inventory(
                &mut provider(&endpoint, Media::Anime),
                &mut storage,
                "100",
                Mode::Full,
                None,
                &Value::Null,
                100
            )
            .is_err()
        );
        handle.join().unwrap();
    }
    let mut source = provider("http://127.0.0.1:1", Media::Anime);
    assert!(
        discover_inventory(
            &mut source,
            &mut storage,
            "invalid",
            Mode::Full,
            None,
            &json!({"domain":"anime","keys":[2,1],"offset":0}),
            100
        )
        .is_err()
    );
}

#[test]
fn incremental_inventory_discovers_backdated_additions_and_confirms_absences() {
    let database = Database::start();
    let mut storage =
        PostgresStore::connect(database.url.as_str(), "net.myanimelist", &["anime"]).unwrap();
    let options = SyncOptions::default();
    let mut detailed = batch("anime", &[1, 2]);
    let full = &mut detailed["data"][0]["full"];
    full["score"] = json!(9);
    let images = json!({"jpg":{"image_url":"https://example.test/image.jpg"}});
    full["images"] = images.clone();
    full["approved"] = json!(true);
    full["external"] = json!([{"name":"AniList","url":"https://anilist.co/anime/8"}]);
    let episode = json!({"mal_id":1,"title":"First episode","title_japanese":null,
        "title_romanji":"First episode","aired":"2026-01-01T00:00:00Z",
        "duration":1440,"filler":false,"recap":false});
    detailed["data"][0]["episodes"] = json!([episode]);
    let (endpoint, handle) = server(vec![
        reply(ANIME_IDS, catalogue(&[1, 2], &[])),
        reply("/anime/bulk?ids=", detailed),
    ]);
    let first = sync(
        &mut provider(&endpoint, Media::Anime),
        &mut storage,
        options,
        100,
        |_, _| {},
    )
    .unwrap();
    assert_eq!(first.report.fetched, 2);
    handle.join().unwrap();
    let (endpoint, handle) = server(vec![
        reply(ANIME_IDS, catalogue(&[1, 3], &[])),
        reply("updated_at=0", inventory(&[])),
        reply("/anime/bulk?ids=", missing_in_batch("anime", &[3], &[2])),
        reply("/anime/bulk?ids=2&", missing_in_batch("anime", &[], &[2])),
        missing_detail("/anime/2/full HTTP"),
    ]);
    let incremental = sync(
        &mut provider(&endpoint, Media::Anime),
        &mut storage,
        options,
        200,
        |_, _| {},
    )
    .unwrap();
    assert_eq!(incremental.report.fetched, 2);
    assert!(storage.get("anime:2").unwrap().unwrap().deleted);
    assert!(!storage.get("anime:3").unwrap().unwrap().deleted);
    let payload = storage.get("anime:1").unwrap().unwrap().payload;
    assert_eq!(payload["mal_id"], 1);
    assert_eq!(payload["approved"], true);
    assert_eq!(payload["external"][0]["url"], "https://anilist.co/anime/8");
    assert!(payload.get("score").is_none());
    assert_eq!(payload["images"], images);
    assert_eq!(payload["episodes"], 12);
    assert_eq!(payload["episode_records"], json!([episode]));
    handle.join().unwrap();
}

#[test]
fn scheduled_refresh_metrics_count_changes_not_signaled_by_the_feed() {
    let (_database, mut store) = inventory_store(&["anime"]);
    let mut baseline = batch("anime", &[1, 2]);
    baseline["data"][0]["episodes"] = json!([{"mal_id":1,"title":"Original"}]);
    let (endpoint, handle) = server(vec![
        reply(ANIME_IDS, catalogue(&[1, 2], &[])),
        reply("/anime/bulk?ids=1%2C2&", baseline.clone()),
    ]);
    sync(
        &mut provider(&endpoint, Media::Anime),
        &mut store,
        SyncOptions::default(),
        100,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    baseline["data"][0]["episodes"][0]["title"] = json!("Corrected without a feed event");
    let (endpoint, handle) = server(vec![
        reply(ANIME_IDS, catalogue(&[1, 2], &[])),
        reply("updated_at=0", inventory(&[])),
        reply("/anime/bulk?ids=1%2C2&", baseline),
    ]);
    let run = sync(
        &mut provider(&endpoint, Media::Anime),
        &mut store,
        SyncOptions::default(),
        100 + 30 * 86_400,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    let count = &run.report.acquisition_reasons["scheduled_refresh"];
    assert_eq!((count.observed, count.changed), (2, 1));
    assert_eq!(run.report.acquisition_reasons.len(), 1);
    assert_eq!(
        store.get("anime:1").unwrap().unwrap().payload["episode_records"][0]["title"],
        "Corrected without a feed event"
    );
}

#[test]
fn interrupted_bootstrap_preserves_committed_records_and_resumes() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let database = Database::start();
    let mut storage =
        PostgresStore::connect(database.url.as_str(), "net.myanimelist", &["anime"]).unwrap();
    let mut details = batch("anime", &[1, 2]);
    details["data"][1]["full"]["approved"] = json!(false);
    let (endpoint, handle) = server(vec![
        reply(ANIME_IDS, catalogue(&[1], &[2])),
        reply("/anime/bulk?ids=1%2C2&", details),
    ]);
    let interrupted = catch_unwind(AssertUnwindSafe(|| {
        sync(
            &mut provider(&endpoint, Media::Anime),
            &mut storage,
            SyncOptions::default(),
            100,
            |phase, report| {
                if phase == trakkin_mappings_source::Phase::Committed && report.fetched == 2 {
                    panic!("fixture interruption");
                }
            },
        )
    }));
    assert!(interrupted.is_err());
    assert!(storage.get("anime:1").unwrap().is_some());
    assert_eq!(
        storage.get("anime:2").unwrap().unwrap().metadata["catalogue_status"],
        "unapproved"
    );
    handle.join().unwrap();
    let endpoint = "http://127.0.0.1:1";
    let completed = sync(
        &mut provider(endpoint, Media::Anime),
        &mut storage,
        SyncOptions::default(),
        200,
        |_, _| {},
    )
    .unwrap();
    assert!(completed.report.complete);
    assert_eq!(completed.report.fetched, 2);
    assert!(storage.get("anime:2").unwrap().is_some());
}

#[test]
fn full_reconciliation_retains_existing_records_and_only_confirms_record_404s() {
    let database = Database::start();
    let mut storage =
        PostgresStore::connect(database.url.as_str(), "net.myanimelist", &["anime"]).unwrap();
    let options = SyncOptions::default();
    let (endpoint, handle) = server(vec![
        reply(ANIME_IDS, catalogue(&[1, 2, 3], &[])),
        reply("/anime/bulk?ids=", batch("anime", &[1, 2, 3])),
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
    let (endpoint, handle) = server(vec![
        reply(ANIME_IDS, catalogue(&[1], &[])),
        reply("/anime/bulk?ids=", missing_in_batch("anime", &[1, 2], &[3])),
        reply("/anime/bulk?ids=3&", missing_in_batch("anime", &[], &[3])),
        missing_detail("/anime/3/full HTTP"),
    ]);
    let full = sync(
        &mut provider(&endpoint, Media::Anime),
        &mut storage,
        SyncOptions {
            full: true,
            ..options
        },
        200,
        |_, _| {},
    )
    .unwrap();
    assert!(full.report.complete);
    assert_eq!(full.report.fetched, 3);
    assert!(!storage.get("anime:2").unwrap().unwrap().deleted);
    assert!(storage.get("anime:3").unwrap().unwrap().deleted);
    assert_eq!(
        storage.get("anime:1").unwrap().unwrap().metadata["provider"],
        "tenrai"
    );
    handle.join().unwrap();
}

#[test]
fn full_sync_persists_batched_records() {
    let database = Database::start();
    let mut storage =
        PostgresStore::connect(database.url.as_str(), "net.myanimelist", &["anime"]).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        for index in 0..5 {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&mut stream);
            let body = match index {
                0 => {
                    assert!(request.contains(ANIME_IDS));
                    catalogue(&(1..=26).collect::<Vec<_>>(), &[])
                }
                1..=2 => archive(json!([]), 1, 0, false),
                _ => {
                    let (domain, ids) = detail_request(&request);
                    assert_eq!(domain, "anime");
                    batch(&domain, &ids)
                }
            };
            write_reply(&mut stream, reply("", body), "0");
        }
    });
    let mut source = provider(&endpoint, Media::Anime);
    let budget = source.request_counter().unwrap();
    let summary = sync(
        &mut source,
        &mut storage,
        SyncOptions::default(),
        100,
        |_, _| {},
    )
    .unwrap();
    assert!(summary.report.complete);
    assert_eq!(summary.report.fetched, 26);
    assert_eq!(summary.report.changed, 26);
    assert_eq!(budget.used(), 5);
    assert_eq!(storage.inspect("", 100, false).unwrap().len(), 26);
    assert_eq!(
        trakkin_mappings_source::status(&mut storage)
            .unwrap()
            .scopes[0]
            .last_run
            .as_ref()
            .unwrap()
            .report
            .fetched,
        26
    );
    handle.join().unwrap();
}
