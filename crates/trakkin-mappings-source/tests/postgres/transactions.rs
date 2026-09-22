use std::collections::BTreeMap;

use serde_json::json;
use trakkin_mappings_source::storage::Update;

use super::{commit, database, reopen};

#[test]
fn batches_and_sync_state_roll_back_together() {
    let (_database, _, mut store) = database("atomic");
    store.begin().unwrap();
    let broken = BTreeMap::from([
        (
            "media:1".into(),
            Update::record(&json!({"id":1}), json!({})).unwrap(),
        ),
        (
            "media:missing".into(),
            Update {
                content: None,
                metadata: json!({}),
            },
        ),
    ]);
    assert!(commit(&mut store, broken).is_err());
    assert_eq!(store.revision().unwrap(), 0);
    assert!(store.inspect("", 10, true).unwrap().is_empty());
    assert_eq!(store.state().unwrap(), json!({}));
    commit(
        &mut store,
        BTreeMap::from([
            (
                "media:1".into(),
                Update::record(&json!({"id":1}), json!({})).unwrap(),
            ),
            (
                "episode:2".into(),
                Update::record(&json!({"id":2}), json!({})).unwrap(),
            ),
        ]),
    )
    .unwrap();
    assert_eq!(store.revision().unwrap(), 1);
    assert_eq!(store.state().unwrap()["watermark"], 100);
    assert_eq!(store.validate().unwrap(), 2);
}

#[test]
fn mixed_batches_preserve_latest_payloads_and_metadata_only_tombstones() {
    let (_database, _, mut store) = database("mixed_batches");
    store.begin().unwrap();
    commit(
        &mut store,
        BTreeMap::from([
            (
                "media:1".into(),
                Update::record(&json!({"id":1,"version":1}), json!({})).unwrap(),
            ),
            (
                "media:2".into(),
                Update::deletion(&json!({"reason":"missing"}), json!({})).unwrap(),
            ),
            (
                "media:3".into(),
                Update::record(&json!({"id":3}), json!({})).unwrap(),
            ),
        ]),
    )
    .unwrap();
    commit(
        &mut store,
        BTreeMap::from([(
            "media:1".into(),
            Update::record(&json!({"id":1,"version":2}), json!({})).unwrap(),
        )]),
    )
    .unwrap();
    let live = store.get("media:1").unwrap().unwrap();
    let deleted = store.get("media:2").unwrap().unwrap();
    commit(
        &mut store,
        BTreeMap::from([
            (
                "media:1".into(),
                Update {
                    content: None,
                    metadata: json!({"refreshed":true}),
                },
            ),
            (
                "media:2".into(),
                Update {
                    content: None,
                    metadata: json!({"refreshed":true}),
                },
            ),
            (
                "media:3".into(),
                Update::deletion(&json!({"reason":"removed"}), json!({})).unwrap(),
            ),
            (
                "media:4".into(),
                Update::record(&json!({"id":4}), json!({})).unwrap(),
            ),
        ]),
    )
    .unwrap();
    for previous in [live, deleted] {
        let current = store.get(&previous.key).unwrap().unwrap();
        assert_eq!(current.revision, 3);
        assert_eq!(current.payload, previous.payload);
        assert_eq!(current.hash, previous.hash);
        assert_eq!(current.deleted, previous.deleted);
        assert_eq!(current.metadata, json!({"refreshed":true}));
    }
    assert!(store.get("media:3").unwrap().unwrap().deleted);
    assert_eq!(
        store.get("media:4").unwrap().unwrap().payload,
        json!({"id":4})
    );
    assert_eq!(store.validate().unwrap(), 4);
    assert_eq!(store.state().unwrap(), json!({"version":1,"watermark":100}));
}

#[test]
fn source_locks_exclude_other_domains_but_allow_readers_and_release_on_disconnect() {
    let (database, source, mut first) = database("locks");
    first.begin().unwrap();
    let mut other = reopen(&database, &source, &["media"]);
    assert!(other.begin().is_err());
    assert!(other.inspect("", 1, true).unwrap().is_empty());
    drop(first);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match other.begin() {
            Ok(()) => break,
            Err(error)
                if error.to_string().contains("Another ingestion writer")
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => panic!("{error:#}"),
        }
    }
}
