use std::collections::BTreeMap;

use serde_json::json;
use trakkin_mappings_source::{
    Mode, SyncOptions,
    storage::{Update, catalog::Catalog, native_search::NativeSearch},
    testing::publish,
};

use super::{Fixture, commit, database, inspection_connection, reopen};

#[test]
fn catalog_reads_all_published_sources_without_local_adapters() {
    let (db, source, mut writer) = database("catalog");
    let (runtime, mut connection) = inspection_connection(&db);
    let pool = runtime
        .block_on(sqlx::PgPool::connect(db.url.as_str()))
        .unwrap();
    let catalog = Catalog::new(pool);
    let search = async |term| {
        let page = catalog
            .search_page(&NativeSearch::plain(term), None, 10)
            .await;
        page.unwrap().records.len()
    };
    assert_eq!(runtime.block_on(search("")), 0);

    writer.begin().unwrap();
    publish(
        &mut writer,
        &[
            ("media:1", json!({}), json!({})),
            ("episode:2", json!({}), json!({"parent":"media:1"})),
        ],
    );
    writer
        .remember_parent_hints(&[
            ("episode:2".into(), "media:other".into()),
            ("episode:3".into(), "media:1".into()),
        ])
        .unwrap();
    writer.finish().unwrap();
    let mut other = reopen(&db, "test.other", &["media"]);
    other.begin().unwrap();
    publish(&mut other, &[("media:1", json!({}), json!({}))]);
    other.finish().unwrap();

    runtime.block_on(async {
        sqlx::query(
            r#"INSERT INTO ingestion.projections (
                 source, key, revision, document, state,
                 search_terms, fields
             )
             SELECT
                 source,
                 key,
                 revision,
                 convert_to(json_build_object(
                     'reference', ingestion.native_reference(source, key),
                     'revision', revision,
                     'state', 'present'
                 )::text, 'UTF8') AS document,
                 'present' AS state,
                 strip(to_tsvector('simple', 'blue sky')) AS search_terms,
                 '{"format":"TV_100%", "episodes":12}' AS fields
             FROM ingestion.records"#,
        )
        .execute(&mut connection)
        .await
        .unwrap();
        assert_eq!(
            catalog.sources().await.unwrap(),
            ["test.catalog", "test.other"]
        );
        let stats = catalog.source_stats().await.unwrap();
        assert_eq!(stats["test.catalog"].items, 2);
        assert_eq!(stats["test.other"].items, 1);
        assert!(!stats["test.catalog"].published);
        assert_eq!(search("sky").await, 3);
        assert_eq!(search("Bl sk").await, 3);
        assert_eq!(search("sky blues").await, 0);
        let query = NativeSearch::plain("");
        let first = catalog.search_page(&query, None, 1).await.unwrap();
        let next = catalog
            .search_page(&query, Some(first.next.as_ref().unwrap()), 2)
            .await
            .unwrap();
        assert_ne!(first.records[0].reference, next.records[0].reference);
        assert!(next.next.is_none());
        let parent = "test.catalog://media/1".parse().unwrap();
        let entry = catalog.inspect(&parent).await.unwrap();
        assert_eq!(entry.state, "Present");
        assert_eq!(
            entry.metadata,
            [
                ("episodes".into(), "12".into()),
                ("format".into(), "TV_100%".into())
            ]
        );
        assert_eq!(entry.document.unwrap().reference, parent);
        let children = catalog.children(&parent, 10).await.unwrap();
        assert_eq!(children, ["test.catalog://episode/2".parse().unwrap()]);
        let other = "test.catalog://media/other".parse().unwrap();
        assert!(catalog.children(&other, 10).await.unwrap().is_empty());
        let query = NativeSearch::plain("sky").in_namespace(&source);
        let page = catalog.search_page(&query, None, 10).await.unwrap();
        assert_eq!(page.records.len(), 2);
        assert!(
            page.records
                .iter()
                .all(|doc| doc.reference.namespace() == source)
        );
        let reference: String = sqlx::query_scalar(
            "UPDATE ingestion.native_projection SET key = 'media:region:42'
             WHERE source = 'test.other' RETURNING reference",
        )
        .fetch_one(&mut connection)
        .await
        .unwrap();
        assert_eq!(reference, "test.other://media/region:42");
    });
    writer.begin().unwrap();
    commit(
        &mut writer,
        BTreeMap::from([
            (
                "media:1".into(),
                Update::record(&json!({"updated":true}), json!({})).unwrap(),
            ),
            (
                "episode:2".into(),
                Update::deletion(&json!({}), json!({})).unwrap(),
            ),
        ]),
    )
    .unwrap();
    writer.finish().unwrap();
    let stats = runtime.block_on(catalog.source_stats()).unwrap();
    assert_eq!(stats["test.catalog"].items, 1);
    assert_eq!(stats["test.other"].items, 1);

    writer.begin().unwrap();
    commit(
        &mut writer,
        BTreeMap::from([
            (
                "media:1".into(),
                Update {
                    content: None,
                    metadata: json!({"seen": true}),
                },
            ),
            (
                "episode:2".into(),
                Update::record(&json!({}), json!({})).unwrap(),
            ),
            (
                "media:3".into(),
                Update::deletion(&json!({}), json!({})).unwrap(),
            ),
        ]),
    )
    .unwrap();
    writer.finish().unwrap();
    let stats = runtime.block_on(catalog.source_stats()).unwrap();
    assert_eq!(stats["test.catalog"].items, 2);
    assert_eq!(stats["test.other"].items, 1);
}

#[test]
fn status_reports_successful_and_pending_domain_selections_without_loading_payloads() {
    let (database, source, mut store) = database("status");
    let empty = trakkin_mappings_source::status(&mut store).unwrap();
    assert_eq!(empty.source, source);
    assert_eq!(empty.revision, 0);
    assert!(empty.scopes.is_empty());
    drop(store);
    let mut media = reopen(&database, &source, &["media"]);
    Fixture::new(&source, &["media:1"])
        .sync(&mut media, SyncOptions::default(), 100)
        .unwrap();
    drop(media);
    let mut episodes = reopen(&database, &source, &["episode"]);
    let mut fixture = Fixture::new(&source, &["episode:1", "episode:2"]);
    fixture.batch_size = 1;
    fixture.fail_key = Some("episode:2".into());
    assert!(
        fixture
            .sync(&mut episodes, SyncOptions::default(), 200)
            .is_err()
    );
    let status = trakkin_mappings_source::status(&mut episodes).unwrap();
    assert_eq!(status.scopes.len(), 2);
    let pending = &status.scopes[0];
    assert_eq!(pending.domains, ["episode"]);
    assert!(!pending.initialized);
    let active = pending.active.as_ref().unwrap();
    assert_eq!(active.mode, Mode::Full);
    assert_eq!(active.started_at, 200);
    assert_eq!(active.report.fetched, 1);
    assert_eq!(active.report.changed, 1);
    assert!(!active.report.complete);
    let completed = &status.scopes[1];
    assert_eq!(completed.domains, ["media"]);
    assert!(completed.initialized);
    assert_eq!(completed.watermark, Some(100));
    assert!(completed.active.is_none());
    assert_eq!(completed.last_run.as_ref().unwrap().mode, Mode::Full);
    assert!(episodes.get("media:1").unwrap().is_none());
    assert!(episodes.get("episode:1").unwrap().is_some());
}
