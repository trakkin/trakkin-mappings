use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;
use trakkin_mappings_source::{
    SyncOptions,
    storage::{PostgresStore, Update},
};

use super::{Fixture, commit, database, reopen};

#[test]
fn reconciliation_never_sweeps_an_incomplete_catalogue_and_can_resume() {
    let (_database, source, mut store) = database("reconcile");
    Fixture::new(&source, &["media:1", "media:2", "media:gone"])
        .sync(
            &mut store,
            SyncOptions {
                full: false,

                ..SyncOptions::default()
            },
            100,
        )
        .unwrap();
    let mut fixture = Fixture::new(&source, &["media:1", "media:2"]);
    fixture.pages = vec![vec!["media:1".into()], vec!["media:2".into()]];
    fixture.fail_page = Some(1);
    assert!(
        fixture
            .sync(
                &mut store,
                SyncOptions {
                    full: true,

                    ..SyncOptions::default()
                },
                200
            )
            .is_err()
    );
    assert_eq!(store.inspect("", 10, false).unwrap().len(), 3);
    assert_eq!(store.state().unwrap()["run"]["mode"], "full");
    fixture.fail_page = None;
    fixture
        .sync(&mut store, SyncOptions::default(), 300)
        .unwrap();
    let records = store.inspect("", 10, true).unwrap();
    assert_eq!(records.len(), 3);
    assert!(
        records
            .iter()
            .find(|record| record.key == "media:gone")
            .unwrap()
            .deleted
    );
    assert_eq!(store.inspect("", 10, false).unwrap().len(), 2);
}

#[test]
fn empty_catalogues_cannot_tombstone_existing_records() {
    let (_database, source, mut store) = database("empty");
    Fixture::new(&source, &["media:1"])
        .sync(
            &mut store,
            SyncOptions {
                full: false,

                ..SyncOptions::default()
            },
            100,
        )
        .unwrap();
    assert!(
        Fixture::new(&source, &[])
            .sync(
                &mut store,
                SyncOptions {
                    full: true,

                    ..SyncOptions::default()
                },
                200
            )
            .is_err()
    );
    assert!(!store.inspect("", 10, true).unwrap()[0].deleted);
    assert_eq!(store.revision().unwrap(), 1);
}

#[test]
fn current_parents_follow_committed_records_not_acquisition_hints() {
    let (database, source, mut store) = database("parents");
    let keys = ["episode:1".to_owned(), "episode:2".to_owned()];
    store.begin().unwrap();
    store
        .remember_parent_hints(&[
            (keys[0].clone(), "media:old".into()),
            (keys[1].clone(), "media:unfetched".into()),
        ])
        .unwrap();
    assert!(store.parents(&keys).unwrap().is_empty());
    let write = |store: &mut PostgresStore, update| {
        commit(store, BTreeMap::from([(keys[0].clone(), update)])).unwrap();
    };
    let live = |parent| Update::record(&json!({"id":1}), json!({"parent":parent})).unwrap();
    write(&mut store, live("media:1"));
    let initial = BTreeMap::from([(keys[0].clone(), "media:1".to_owned())]);
    assert_eq!(store.parents(&keys).unwrap(), initial);
    assert!(store.children("media:old", "").unwrap().is_empty());
    let mut other = reopen(&database, &source, &["media"]);
    assert!(other.parents(&keys).unwrap().is_empty());

    let moved = || Update {
        content: None,
        metadata: json!({"parent":"media:2"}),
    };
    let broken = BTreeMap::from([(keys[0].clone(), moved()), (keys[1].clone(), moved())]);
    assert!(commit(&mut store, broken).is_err());
    assert_eq!(store.parents(&keys).unwrap(), initial);
    write(&mut store, moved());
    assert_eq!(store.parents(&keys).unwrap()[&keys[0]], "media:2");
    assert!(store.children("media:1", "").unwrap().is_empty());
    assert_eq!(store.children("media:2", "").unwrap(), ["episode:1"]);

    write(
        &mut store,
        Update::deletion(&json!({}), json!({"parent":"media:2"})).unwrap(),
    );
    assert!(store.parents(&keys).unwrap().is_empty());
    assert!(store.children("media:2", "").unwrap().is_empty());
    assert_eq!(store.parent_hints(&keys).unwrap()[&keys[0]], "media:old");
    write(&mut store, live("media:1"));
    assert_eq!(store.parents(&keys).unwrap(), initial);
    write(
        &mut store,
        Update {
            content: None,
            metadata: json!({}),
        },
    );
    assert!(store.parents(&keys).unwrap().is_empty());
}

#[test]
fn parent_memberships_are_reconciled_with_bounded_database_reads() {
    let (_database, source, mut store) = database("parent");
    store.begin().unwrap();
    for keys in (0..1205).collect::<Vec<_>>().chunks(1000) {
        commit(
            &mut store,
            keys.iter()
                .map(|number| {
                    (
                        format!("episode:{number:04}"),
                        Update::record(&json!({"id":number}), json!({"parent":"media:1"})).unwrap(),
                    )
                })
                .collect(),
        )
        .unwrap();
    }
    let mut fixture = Fixture::new(&source, &["media:1"]);
    fixture.membership = Some(("media:1".into(), BTreeSet::new()));
    fixture
        .sync(
            &mut store,
            SyncOptions {
                full: false,

                ..SyncOptions::default()
            },
            200,
        )
        .unwrap();
    assert!(store.children("media:1", "").unwrap().is_empty());
    assert_eq!(store.inspect("", 1000, false).unwrap().len(), 1);
    assert_eq!(store.validate().unwrap(), 1206);
}

#[test]
fn a_nonempty_domain_cannot_hide_an_empty_required_catalogue() {
    let (_database, source, mut store) = database("empty_domain");
    Fixture::new(&source, &["media:1", "episode:1"])
        .sync(
            &mut store,
            SyncOptions {
                full: false,

                ..SyncOptions::default()
            },
            100,
        )
        .unwrap();
    let mut fixture = Fixture::new(&source, &["media:1"]);
    fixture.required_domains = vec!["media".into(), "episode".into()];
    assert!(
        fixture
            .sync(
                &mut store,
                SyncOptions {
                    full: true,

                    ..SyncOptions::default()
                },
                200
            )
            .is_err()
    );
    assert_eq!(store.inspect("", 10, false).unwrap().len(), 2);
}

#[test]
fn child_moves_survive_parent_updates_in_either_page_order() {
    for old_first in [true, false] {
        let (_database, source, mut store) = database("move");
        store.begin().unwrap();
        commit(
            &mut store,
            BTreeMap::from([
                (
                    "episode:100".into(),
                    Update::record(&json!({"id":100}), json!({"parent":"media:old"})).unwrap(),
                ),
                (
                    "episode:200".into(),
                    Update::record(&json!({"id":200}), json!({"parent":"media:unrelated"}))
                        .unwrap(),
                ),
            ]),
        )
        .unwrap();
        let mut fixture = Fixture::new(&source, &["media:old", "media:new", "episode:100"]);
        fixture.pages = vec![
            vec!["media:old".into()],
            vec!["media:new".into(), "episode:100".into()],
        ];
        fixture.membership_pages = vec![
            Some(("media:old".into(), BTreeSet::new())),
            Some(("media:new".into(), BTreeSet::from(["episode:100".into()]))),
        ];
        fixture
            .metadata
            .insert("episode:100".into(), json!({"parent":"media:new"}));
        if !old_first {
            fixture.pages.reverse();
            fixture.membership_pages.reverse();
        }
        fixture
            .sync(
                &mut store,
                SyncOptions {
                    full: false,

                    ..SyncOptions::default()
                },
                200,
            )
            .unwrap();
        let records = store.inspect("", 10, true).unwrap();
        let moved = records
            .iter()
            .find(|record| record.key == "episode:100")
            .unwrap();
        assert!(!moved.deleted);
        assert_eq!(moved.metadata["parent"], "media:new");
        assert!(
            !records
                .iter()
                .find(|record| record.key == "episode:200")
                .unwrap()
                .deleted
        );
    }
}

#[test]
fn deleted_roots_resume_normal_updates_when_they_reappear() {
    let (_database, source, mut store) = database("verification_lifecycle");
    let mut fixture = Fixture::new(&source, &["media:1"]);
    fixture.queued = true;
    fixture.verification_domains = vec!["media".into()];
    fixture
        .sync(&mut store, SyncOptions::default(), 100)
        .unwrap();
    fixture.records.clear();
    fixture
        .sync(&mut store, SyncOptions::default(), 200)
        .unwrap();
    assert!(store.get("media:1").unwrap().unwrap().deleted);
    fixture.pages = vec![vec![]];
    fixture.fetched.get_mut().unwrap().clear();
    let monthly = fixture
        .sync(&mut store, SyncOptions::default(), 31 * 86400)
        .unwrap();
    assert!(monthly.complete);
    assert!(fixture.fetched.get_mut().unwrap().is_empty());
    fixture
        .records
        .insert("media:1".into(), json!({"id":"media:1","returned":true}));
    fixture.pages = vec![vec!["media:1".into()]];
    fixture
        .sync(&mut store, SyncOptions::default(), 32 * 86400)
        .unwrap();
    let record = store.get("media:1").unwrap().unwrap();
    assert!(!record.deleted);
    assert_eq!(record.payload["returned"], true);
}
