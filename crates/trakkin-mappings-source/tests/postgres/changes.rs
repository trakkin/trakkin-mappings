use std::collections::BTreeMap;

use serde_json::json;
use trakkin_mappings_source::storage::{Cursor, Update};

use super::{commit, database, reopen};

#[test]
fn change_paging_pins_a_revision_and_preserves_metadata_and_deletions() {
    let (_database, _, mut store) = database("changes");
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
