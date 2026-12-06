use std::collections::BTreeMap;

use serde_json::json;
use trakkin_mappings_source::storage::{Cursor, Update};

use super::{commit, database, inspection_connection, reopen};

#[test]
fn change_paging_pins_a_revision_and_preserves_metadata_and_deletions() {
    let (database, source, mut store) = database("changes");
    store.begin().unwrap();
    commit(
        &mut store,
        BTreeMap::from([
            (
                "media:1".into(),
                Update::record(&json!({"id":1}), json!({"parent":"media:old"})).unwrap(),
            ),
            (
                "media:2".into(),
                Update::record(&json!({"id":2}), json!({})).unwrap(),
            ),
        ]),
    )
    .unwrap();
    let first = store.changes(&Cursor::default(), None, 1).unwrap();
    commit(
        &mut store,
        BTreeMap::from([
            (
                "media:1".into(),
                Update {
                    content: None,
                    metadata: json!({"parent":"media:new"}),
                },
            ),
            (
                "media:2".into(),
                Update::deletion(&json!({"reason":"gone"}), json!({})).unwrap(),
            ),
        ]),
    )
    .unwrap();
    let second = store
        .changes(&first.cursor, Some(first.through), 1)
        .unwrap();
    assert_eq!(first.through, 1);
    assert_eq!(second.records[0].key, "media:2");
    assert_eq!(second.records[0].revision, 1);
    let next = store.changes(&second.cursor, None, 100).unwrap();
    assert_eq!(next.records.len(), 2);
    assert_eq!(next.records[0].payload, json!({"id":1}));
    assert_eq!(next.records[0].metadata["parent"], "media:new");
    assert!(next.records[1].deleted);
    assert!(store.prune_history(3).is_err());
    let (runtime, mut client) = inspection_connection(&database);
    runtime
        .block_on(
            sqlx::query(
                "INSERT INTO ingestion.projection_cursor (source, revision, key, fingerprint)
                 VALUES ($1, 2, 'media:1', 'test')",
            )
            .bind(&source)
            .execute(&mut client),
        )
        .unwrap();
    assert!(store.prune_history(2).is_err());
    assert_eq!(store.prune_history(1).unwrap().versions_removed, 0);
    assert!(store.changes(&Cursor::default(), None, 100).is_err());
    assert!(store.changes(&first.cursor, None, 100).is_err());
    assert!(
        store
            .changes(
                &Cursor {
                    revision: 1,
                    key: None
                },
                None,
                100
            )
            .is_ok()
    );
    runtime
        .block_on(
            sqlx::query("UPDATE ingestion.projection_cursor SET key = NULL WHERE source = $1")
                .bind(&source)
                .execute(&mut client),
        )
        .unwrap();
    let pruned = store.prune_history(2).unwrap();
    assert_eq!(pruned.history_floor, 2);
    assert_eq!(pruned.versions_removed, 2);
    assert_eq!(pruned.payloads_removed, 1);
    assert_eq!(store.prune_history(2).unwrap().versions_removed, 0);
    assert!(store.get("media:2").unwrap().unwrap().deleted);
    assert_eq!(store.validate().unwrap(), 2);
}

#[test]
fn pruning_keeps_shared_bodies_and_changes_after_the_floor() {
    let (database, source, mut store) = database("prune");
    store.begin().unwrap();
    let value = |id| Update::record(&json!({"id":id}), json!({})).unwrap();
    commit(
        &mut store,
        BTreeMap::from([("media:1".into(), value(1)), ("episode:1".into(), value(1))]),
    )
    .unwrap();
    for id in 2..=20 {
        commit(&mut store, BTreeMap::from([("media:1".into(), value(id))])).unwrap();
    }
    let mut other = reopen(&database, &source, &["media"]);
    assert!(other.prune_history(19).is_err());
    store.finish().unwrap();
    let pruned = other.prune_history(19).unwrap();
    assert_eq!(pruned.versions_removed, 18);
    assert_eq!(pruned.payloads_removed, 17);
    let repeated = other.prune_history(19).unwrap();
    assert_eq!(
        (repeated.versions_removed, repeated.payloads_removed),
        (0, 0)
    );
    let tail = store
        .changes(
            &Cursor {
                revision: 19,
                key: None,
            },
            None,
            100,
        )
        .unwrap();
    assert_eq!(tail.records.len(), 1);
    assert_eq!(tail.records[0].payload, json!({"id":20}));
    assert_eq!(
        store.get("episode:1").unwrap().unwrap().payload,
        json!({"id":1})
    );
    let final_batch = other.prune_history(20).unwrap();
    assert_eq!(
        (final_batch.versions_removed, final_batch.payloads_removed),
        (1, 1)
    );
    assert_eq!(store.validate().unwrap(), 2);
}

#[test]
fn change_cursors_advance_across_empty_scopes_without_replaying_completed_revisions() {
    let (database, source, mut store) = database("empty_changes");
    store.begin().unwrap();
    commit(
        &mut store,
        BTreeMap::from([(
            "episode:1".into(),
            Update::record(&json!({"id":1}), json!({})).unwrap(),
        )]),
    )
    .unwrap();
    let mut media = reopen(&database, &source, &["media"]);
    let empty = media.changes(&Cursor::default(), None, 10).unwrap();
    assert!(empty.complete && empty.records.is_empty());
    assert_eq!(empty.cursor.revision, 1);
    assert!(empty.cursor.key.is_none());
    commit(
        &mut store,
        BTreeMap::from([(
            "media:1".into(),
            Update::record(&json!({"id":1}), json!({})).unwrap(),
        )]),
    )
    .unwrap();
    let changed = media.changes(&empty.cursor, None, 10).unwrap();
    assert_eq!(changed.records.len(), 1);
    assert!(changed.complete);
    let idle = media.changes(&changed.cursor, None, 10).unwrap();
    assert!(idle.records.is_empty() && idle.complete);
}
