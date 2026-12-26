use serde_json::json;

use super::*;
use crate::{
    projection::Checker,
    storage::{PostgresStore, index_native},
    testing::{Database, publish},
};

#[test]
fn observation_batches_deliver_in_order_and_stop_at_the_first_failure() {
    let database = Database::start();
    let url = database.url.as_str();
    PostgresStore::connect(url, "example", &["media"]).unwrap();
    let connections = NonZeroUsize::new(4).unwrap();
    let mut delivered = Vec::new();
    with_observation_batches(
        url,
        connections,
        0..64u64,
        |reader, batch| {
            assert!(reader.get("example", "media:1")?.is_none());
            std::thread::sleep(std::time::Duration::from_millis((64 - batch) % 5));
            Ok(batch * 2)
        },
        |doubled| {
            delivered.push(doubled);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(
        delivered,
        (0..64).map(|batch| batch * 2).collect::<Vec<_>>()
    );

    let mut delivered = Vec::new();
    let failure = with_observation_batches(
        url,
        connections,
        0..64u64,
        |_, batch| {
            anyhow::ensure!(batch != 37, "batch {batch} failed");
            Ok(batch)
        },
        |batch| {
            delivered.push(batch);
            Ok(())
        },
    )
    .unwrap_err();
    assert_eq!(failure.to_string(), "batch 37 failed");
    assert_eq!(delivered, (0..37).collect::<Vec<_>>());

    let stopped = with_observation_batches(
        url,
        connections,
        0..64u64,
        |_, batch| Ok(batch),
        |batch| {
            anyhow::ensure!(batch != 5, "stopped at {batch}");
            Ok(())
        },
    )
    .unwrap_err();
    assert_eq!(stopped.to_string(), "stopped at 5");
}

#[test]
fn observation_batches_keep_snapshot_budgets_and_missing_keys() {
    let database = Database::start();
    let url = database.url.as_str();
    let source = "example";
    let mut writer = PostgresStore::connect(url, source, &["media"]).unwrap();
    writer.begin().unwrap();
    publish(
        &mut writer,
        &[
            (
                "media:1",
                json!({"id": 1, "repeat": "x".repeat(8192)}),
                json!({}),
            ),
            ("media:2", json!({"id": 2}), json!({})),
        ],
    );
    with_observations(url, |reader| {
        reader.remaining = 3;
        let mut rows = reader.get_many(source, &["media:2", "media:99", "media:1"])?;
        rows.sort_unstable_by(|a, b| a.key.cmp(&b.key));
        assert_eq!(
            rows.iter().map(|row| row.key.as_str()).collect::<Vec<_>>(),
            ["media:1", "media:2"]
        );
        assert!(reader.get(source, "media:1").is_err());
        Ok(())
    })
    .unwrap();
    with_observations(url, |reader| {
        let bytes = reader.remaining_bytes;
        reader.get(source, "media:1")?.unwrap();
        reader.remaining_bytes = bytes - reader.remaining_bytes;
        assert!(reader.remaining_bytes > 8192);
        assert!(
            reader
                .get_many(source, &["media:1", "media:2"])
                .unwrap_err()
                .to_string()
                .contains("byte limit")
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn verification_inputs_cover_members_and_pins_reject_later_changes() {
    let database = Database::start();
    let url = database.url.as_str();
    crate::testing::fixture::install();
    let source = "example.left";
    let mut writer = PostgresStore::connect(url, source, &["item", "part"]).unwrap();
    writer.begin().unwrap();
    let show = |name: &str| json!({"id":1,"kind":"programme","title":name,"first_date":"2025-01-01","parts":[2]});
    let season = |second: &str| {
        json!({"id":2,"kind":"part","number":1,"episodes":[
            {"id":3,"number":1,"date":"2025-01-01"},
            {"id":4,"number":2,"date":second}]})
    };
    publish(
        &mut writer,
        &[
            ("item:1", show("Show"), json!({})),
            ("part:2", season("2025-01-08"), json!({"parent":"item:1"})),
        ],
    );
    index_native(url, source).unwrap();
    let pinned = writer.revision().unwrap();
    let record = trakkin_mappings_language::parse_record(
        "example.left://item/1 :: episode(season=1, episode=1..2) <=> \
         example.left://item/1 :: episode(season=1, episode=1..2)",
        Default::default(),
    )
    .unwrap();
    let inputs = || {
        with_observations(url, |reader| {
            let mut checker = Checker::new(reader);
            checker.prefetch([&record])?;
            assert!(checker.check(&record).is_empty());
            Ok(checker
                .inputs(&record)
                .unwrap()
                .into_iter()
                .map(|input| (input.key, input.revision))
                .collect::<Vec<_>>())
        })
        .unwrap()
    };
    let before = inputs();
    assert_eq!(
        before
            .iter()
            .map(|(key, _)| key.as_str())
            .collect::<Vec<_>>(),
        ["item:1", "part:2"]
    );

    publish(
        &mut writer,
        &[("part:2", season("2025-01-15"), json!({"parent":"item:1"}))],
    );
    let after = inputs();
    assert_ne!(after[1], before[1]);
    assert_eq!(after[0], before[0]);

    publish(
        &mut writer,
        &[("item:1", show("Show"), json!({"annotated": true}))],
    );
    let annotated = inputs();
    assert_eq!(annotated[1], after[1]);
    assert_ne!(annotated[0], after[0]);

    publish(&mut writer, &[("item:1", show("Renamed"), json!({}))]);
    index_native(url, source).unwrap();
    let pins = super::super::Pins::new(BTreeMap::from([(source.to_owned(), pinned)]));
    let findings = with_observations(url, |reader| {
        let mut checker = Checker::new(reader).pinned(&pins);
        checker.prefetch([&record])?;
        Ok(checker.check(&record))
    })
    .unwrap();
    assert!(!findings.is_empty());
    assert!(findings.iter().all(|finding| finding.unavailable()));

    let settled = writer.revision().unwrap();
    let pins = super::super::Pins::new(BTreeMap::from([(source.to_owned(), settled)]));
    let check = |pins: &super::super::Pins| {
        with_observations(url, |reader| {
            let mut checker = Checker::new(reader).pinned(pins);
            checker.prefetch([&record])?;
            Ok(checker.check(&record))
        })
        .unwrap()
    };
    assert!(check(&pins).is_empty());
    publish(
        &mut writer,
        &[("part:2", season("2025-01-22"), json!({"parent":"item:1"}))],
    );
    let findings = check(&pins);
    assert!(!findings.is_empty());
    assert!(findings.iter().all(|finding| finding.unavailable()
        && finding.target.as_ref().map(|target| target.as_str()) == Some("episode")));
    writer.finish().unwrap();
}
