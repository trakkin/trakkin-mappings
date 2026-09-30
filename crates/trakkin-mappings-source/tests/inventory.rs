use serde_json::json;
use trakkin_mappings_source::{
    inventory::{
        DurableInventory, InventoryEntry, InventoryPageRequest, InventoryStage, MissingRecords,
    },
    storage::PostgresStore,
    testing::Database,
};

fn stage_one(inventory: &mut dyn DurableInventory) {
    inventory
        .stage(InventoryStage {
            domains: &["anime"],
            entries: &mut std::iter::once(Ok(InventoryEntry {
                key: "anime:1".into(),
                inline_payload: None,
                reason: None,
            })),
            should_acquire: &|_, local| Ok(local.is_none().then_some("new_record")),
            missing: MissingRecords::Ignore,
        })
        .unwrap();
}

fn page(inventory: &mut dyn DurableInventory) -> Vec<InventoryEntry> {
    inventory
        .page(InventoryPageRequest {
            domain: "anime",
            after: None,
            limit: 1000,
        })
        .unwrap()
}

#[test]
fn worklists_require_a_writer_and_are_scoped_by_source_domains_and_run() {
    let database = Database::start();
    let url = database.url.as_str();
    let mut first = PostgresStore::connect(url, "example.first", &["anime"]).unwrap();
    assert!(first.run_inventory("fixture").is_err());
    first.begin().unwrap();
    assert!(first.run_inventory("").is_err());
    {
        let mut inventory = first.run_inventory("fixture").unwrap();
        stage_one(&mut inventory);
        assert!(inventory.ready("anime").unwrap());
        assert!(inventory.ready("manga").is_err());
        assert_eq!(page(&mut inventory)[0].key, "anime:1");
    }
    assert!(
        !first
            .run_inventory("other-run")
            .unwrap()
            .ready("anime")
            .unwrap()
    );
    first.finish().unwrap();

    let mut both = PostgresStore::connect(url, "example.first", &["anime", "manga"]).unwrap();
    both.begin().unwrap();
    assert!(
        !both
            .run_inventory("fixture")
            .unwrap()
            .ready("anime")
            .unwrap()
    );
    both.finish().unwrap();

    let mut second = PostgresStore::connect(url, "example.second", &["anime"]).unwrap();
    second.begin().unwrap();
    assert!(
        !second
            .run_inventory("fixture")
            .unwrap()
            .ready("anime")
            .unwrap()
    );
    stage_one(&mut second.run_inventory("other-run").unwrap());
    assert!(
        !second
            .run_inventory("fixture")
            .unwrap()
            .ready("anime")
            .unwrap()
    );
    first.begin().unwrap();
    assert!(
        first
            .run_inventory("fixture")
            .unwrap()
            .ready("anime")
            .unwrap()
    );
}

#[test]
fn failed_classification_rolls_back_every_domain_in_the_snapshot() {
    let database = Database::start();
    let domains = &["anime", "episode"];
    let mut store = PostgresStore::connect(database.url.as_str(), "example", domains).unwrap();
    store.begin().unwrap();
    let mut inventory = store.run_inventory("fixture").unwrap();
    let error = inventory
        .stage(InventoryStage {
            domains,
            entries: &mut (1..=501).map(|id| {
                let domain = if id == 501 { "episode" } else { "anime" };
                Ok(InventoryEntry {
                    key: format!("{domain}:{id}"),
                    inline_payload: None,
                    reason: None,
                })
            }),
            should_acquire: &|entry, _| {
                anyhow::ensure!(entry.key != "episode:501", "fixture classification failure");
                Ok(Some("fixture"))
            },
            missing: MissingRecords::Ignore,
        })
        .unwrap_err();
    assert_eq!(error.to_string(), "fixture classification failure");
    assert!(!inventory.ready("anime").unwrap());
    assert!(!inventory.ready("episode").unwrap());
    assert!(page(&mut inventory).is_empty());
    stage_one(&mut inventory);
    assert!(inventory.ready("anime").unwrap());
}

#[test]
fn published_worklist_resumes_after_reconnecting() {
    let database = Database::start();
    let url = database.url.as_str();
    let payload = json!({"title":"Saved observation"});
    {
        let mut store = PostgresStore::connect(url, "example", &["anime"]).unwrap();
        store.begin().unwrap();
        store
            .run_inventory("fixture")
            .unwrap()
            .stage(InventoryStage {
                domains: &["anime"],
                entries: &mut [
                    InventoryEntry {
                        key: "anime:1".into(),
                        inline_payload: None,
                        reason: None,
                    },
                    InventoryEntry {
                        key: "anime:2".into(),
                        inline_payload: Some(payload.clone()),
                        reason: None,
                    },
                ]
                .into_iter()
                .map(Ok),
                should_acquire: &|entry, _| {
                    Ok(entry.inline_payload.is_some().then_some("archive_changed"))
                },
                missing: MissingRecords::Ignore,
            })
            .unwrap();
        store.finish().unwrap();
    }

    let mut store = PostgresStore::connect(url, "example", &["anime"]).unwrap();
    store.begin().unwrap();
    let mut inventory = store.run_inventory("fixture").unwrap();
    assert!(inventory.ready("anime").unwrap());
    let rows = page(&mut inventory);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].key, "anime:2");
    assert_eq!(rows[0].inline_payload, Some(payload));
    assert_eq!(rows[0].reason.as_deref(), Some("archive_changed"));
}
