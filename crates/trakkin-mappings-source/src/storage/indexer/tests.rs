use std::collections::BTreeMap;

use serde_json::json;

use super::*;
use crate::{
    storage::{Commit, PostgresStore, Update},
    testing::{Database, publish},
};

fn set_incompatible_projection(client: &mut Session, source: &'static str) {
    let mut projection = crate::testing::fixture::source(source);
    projection.projection_revision += 1;
    client
        .execute(
            "UPDATE ingestion.projection_cursor SET fingerprint=$2 WHERE source=$1",
            &[&source, &projection.fingerprint()],
        )
        .unwrap();
}

#[test]
fn indexer_catches_up_to_a_fixed_revision_while_the_writer_is_open() {
    crate::testing::fixture::install();
    let database = Database::start();
    let url = database.url.as_str();
    let source = "example.left";
    let mut writer = PostgresStore::connect(url, source, &["item", "part"]).unwrap();
    writer.begin().unwrap();
    let mut projector = NativeIndexer::connect(url, source).unwrap();
    for (id, title) in [(1, "First title"), (2, "Second title")] {
        let key = format!("item:{id}");
        publish(
            &mut writer,
            &[(
                &key,
                json!({"id":id,"kind":"show","title":title}),
                json!({}),
            )],
        );
    }
    assert!(projector.step(Some(1)).unwrap());
    let projected = |projector: &mut NativeIndexer| {
        projector.client.query_one(
            "SELECT array_agg(key ORDER BY key) FROM ingestion.native_projection WHERE source=$1",
            &[&source],
        ).unwrap().get::<Vec<String>, _>(0)
    };
    assert_eq!(projected(&mut projector), ["item:1"]);
    assert!(projector.step(None).unwrap());
    assert!(projector.step(Some(1)).unwrap());
    assert_eq!(projected(&mut projector), ["item:1", "item:2"]);
    writer.finish().unwrap();
}

#[test]
fn interrupted_reprojection_matches_a_clean_rebuild_after_refresh_only_revisions() {
    use std::time::Instant;
    crate::testing::fixture::install();
    let database = Database::start();
    let url = database.url.as_str();
    let source = "example.left";
    let mut writer = PostgresStore::connect(url, source, &["item", "part"]).unwrap();
    let mut client = ingestion_client(url).unwrap();
    let volumes = |client: &mut Session| {
        let row = client.query_one(
            "SELECT (SELECT count(*) FROM ingestion.record_versions WHERE source=$1),
                coalesce(sum(octet_length(payload)),0)::bigint,
                pg_total_relation_size('ingestion.record_history') + pg_total_relation_size('ingestion.records') + pg_total_relation_size('ingestion.payloads'),
                pg_wal_lsn_diff(pg_current_wal_insert_lsn(),'0/0')::bigint
             FROM ingestion.payloads WHERE source=$1", &[&source],
        ).unwrap();
        (
            row.get::<i64, _>(0),
            row.get::<i64, _>(1),
            row.get::<i64, _>(2),
            row.get::<i64, _>(3),
        )
    };
    let signature = |client: &mut Session| {
        client.query_one("SELECT md5(string_agg(p.key||encode(p.document,'hex')||i.digest,',' ORDER BY p.key)) FROM ingestion.native_projection p JOIN ingestion.item i USING(source,key) WHERE p.source=$1",&[&source]).unwrap().get::<String,_>(0)
    };
    let keys = (1..=257).map(|n| format!("item:{n}")).collect::<Vec<_>>();
    let mut previous = volumes(&mut client);
    writer.begin().unwrap();
    for refresh in 0..4 {
        let inputs=keys.iter().enumerate().map(|(index,key)|(key.as_str(),json!({"id":index+1,"kind":"film","title":format!("Feature {index}"),"payload":"x".repeat(2048)}),json!({"refresh":refresh}))).collect::<Vec<_>>();
        let now = Instant::now();
        publish(&mut writer, &inputs);
        let publication = now.elapsed();
        let now = Instant::now();
        index_native(url, source).unwrap();
        let projection = now.elapsed();
        let current = volumes(&mut client);
        eprintln!(
            "mirror refresh={refresh} publish={publication:?} project={projection:?} versions={} payload_delta={} storage_delta={} wal={}",
            current.0,
            current.1 - previous.1,
            current.2 - previous.2,
            current.3 - previous.3
        );
        if refresh > 0 {
            assert_eq!(current.1, previous.1);
        }
        previous = current;
    }
    writer.finish().unwrap();
    let expected = signature(&mut client);
    set_incompatible_projection(&mut client, source);
    let now = Instant::now();
    assert!(!refresh_native(url, source).unwrap());
    assert!(client.query_one("SELECT rebuilding AND key IS NOT NULL FROM ingestion.projection_cursor WHERE source=$1",&[&source]).unwrap().get::<bool,_>(0));
    assert_eq!(signature(&mut client), expected);
    assert!(refresh_native(url, source).unwrap());
    assert_eq!(signature(&mut client), expected);
    eprintln!("mirror resume={:?}", now.elapsed());
    let now = Instant::now();
    rebuild_native(url, source).unwrap();
    assert_eq!(signature(&mut client), expected);
    assert_eq!(volumes(&mut client).0, previous.0);
    assert!(
        !client
            .query_one(
                "SELECT rebuilding FROM ingestion.projection_cursor WHERE source=$1",
                &[&source]
            )
            .unwrap()
            .get::<bool, _>(0)
    );
    eprintln!("mirror rebuild={:?}", now.elapsed());
}

#[test]
fn indexer_rewrites_items_only_when_their_facts_change() {
    crate::testing::fixture::install();
    let database = Database::start();
    let url = database.url.as_str();
    let source = "example.left";
    let mut writer = PostgresStore::connect(url, source, &["item", "part"]).unwrap();
    writer.begin().unwrap();
    let mut commit = |update: Update| {
        writer
            .commit(Commit {
                state: &json!({}),
                batch: &crate::storage::Batch {
                    updates: BTreeMap::from([("item:1".to_owned(), update)]),
                },
                seen: &[],
                run_id: "items",
            })
            .unwrap();
        index_native(url, source).unwrap();
    };
    let media = |title: &str, popularity: u64| {
        json!({"id":1,"kind":"show","format":"TV","episodes":12,
            "popularity":popularity,"native_title":title})
    };
    let item = || {
        let mut session = Session::read_only(url).unwrap();
        let mut transaction = session.snapshot().unwrap();
        let row = transaction
            .query_opt(
                "SELECT item.revision, string_agg(title.title, ',' ORDER BY title.position)
                 FROM ingestion.item AS item
                 LEFT JOIN ingestion.item_title AS title USING (source, key)
                 WHERE item.source = $1 GROUP BY item.revision",
                &[&source],
            )
            .unwrap()
            .map(|row| (row.get::<i64, _>(0), row.get::<Option<String>, _>(1)));
        transaction.commit().unwrap();
        row
    };
    let fields = || {
        let mut session = Session::read_only(url).unwrap();
        session
            .query_one(
                "SELECT count(*) FROM ingestion.field_values JOIN ingestion.projections
                 USING (projection_id) WHERE source=$1",
                &[&source],
            )
            .unwrap()
            .get::<i64, _>(0)
    };
    commit(Update::record(&media("最初", 1), json!({})).unwrap());
    assert_eq!(fields(), 3);
    let (first, titles) = item().unwrap();
    assert_eq!(titles.as_deref(), Some("最初"));
    commit(Update::record(&media("最初", 2), json!({})).unwrap());
    assert_eq!(item().unwrap().0, first);
    commit(Update::record(&media("二番目", 2), json!({})).unwrap());
    let (renamed, titles) = item().unwrap();
    assert!(renamed > first);
    assert_eq!(titles.as_deref(), Some("二番目"));
    let mut without_format = media("二番目", 2);
    without_format["format"] = Value::Null;
    commit(Update::record(&without_format, json!({})).unwrap());
    assert_eq!(fields(), 2);
    assert_eq!(item().unwrap().0, renamed);
    commit(Update::deletion(&media("二番目", 2), json!({})).unwrap());
    assert_eq!(item(), None);
    assert_eq!(fields(), 0);
    writer.finish().unwrap();
}

#[test]
fn indexer_materializes_entries_but_not_the_records_inside_them() {
    crate::testing::fixture::install();
    let database = Database::start();
    let url = database.url.as_str();
    let source = "example.left";
    let mut writer = PostgresStore::connect(url, source, &["item", "part"]).unwrap();
    writer.begin().unwrap();
    publish(
        &mut writer,
        &[
            ("item:1", json!({"id":1,"kind":"series"}), json!({})),
            (
                "part:2",
                json!({"id":2,"kind":"part"}),
                json!({"parent":"item:1"}),
            ),
        ],
    );
    let mut projector = NativeIndexer::connect(url, source).unwrap();
    assert!(projector.step(None).unwrap());
    let keys = |projector: &mut NativeIndexer, sql| {
        projector
            .client
            .query_one(sql, &[&source])
            .unwrap()
            .get::<Vec<String>, _>(0)
    };
    assert_eq!(
        keys(
            &mut projector,
            "SELECT array_agg(key ORDER BY key) FROM ingestion.native_projection WHERE source=$1"
        ),
        ["item:1"]
    );
    let item = projector
        .client
        .query_one(
            "SELECT reference, kind FROM ingestion.item WHERE source=$1 AND key='item:1'",
            &[&source],
        )
        .unwrap();
    assert_eq!(item.get::<String, _>(0), "example.left://item/1");
    assert_eq!(item.get::<String, _>(1), "series");
    writer.finish().unwrap();
}

#[test]
fn rebuilding_the_native_index_backfills_images() {
    crate::testing::fixture::install();
    let database = Database::start();
    let url = database.url.as_str();
    let source = "example.left";
    let mut writer = PostgresStore::connect(url, source, &["item", "part"]).unwrap();
    writer.begin().unwrap();
    publish(
        &mut writer,
        &[(
            "item:1",
            json!({"id":1,"kind":"film","title":"Fixture",
                "image":"https://images.example/1.jpg"}),
            json!({}),
        )],
    );
    writer.finish().unwrap();
    index_native(url, source).unwrap();
    let mut client = ingestion_client(url).unwrap();
    let missing = br#"{"reference":"example.left://item/1","state":"present"}"#;
    client
        .execute(
            "UPDATE ingestion.projections SET document=$2 WHERE source=$1",
            &[&source, &missing.as_slice()],
        )
        .unwrap();
    let projection = |client: &mut Session| {
        let query = "SELECT revision, document FROM ingestion.projections WHERE source=$1";
        let row = client.query_one(query, &[&source]).unwrap();
        let document = crate::storage::documents::Decoder::default()
            .decode(row.get(1))
            .unwrap();
        (row.get::<i64, _>(0), document.image_url)
    };

    index_native(url, source).unwrap();
    assert_eq!(projection(&mut client), (1, None));
    set_incompatible_projection(&mut client, source);
    index_native(url, source).unwrap();
    assert_eq!(
        projection(&mut client),
        (1, Some("https://images.example/1.jpg".into()))
    );
    rebuild_native(url, source).unwrap();
    assert_eq!(
        projection(&mut client),
        (1, Some("https://images.example/1.jpg".into()))
    );
}
