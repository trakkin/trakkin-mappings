use serde_json::json;
use trakkin_mappings_language::parse_record;
use trakkin_mappings_source::{
    projection::{FindingKind, alignment, check},
    registry::install,
    storage::{PostgresStore, with_observations},
    testing::{Database, publish},
};

#[test]
fn episode_orders_have_independent_pages_starting_with_the_preferred_order() {
    install(&[source_tvdb::DEFINITION]);
    let db = Database::start();
    let url = db.url.as_str();
    let mut writer = PostgresStore::connect(url, "com.thetvdb", &["series"]).unwrap();
    let episodes = (1..=1001)
        .map(|n| json!({"id": n, "seasonNumber": 1, "number": n}))
        .collect::<Vec<_>>();
    let series = json!({
        "series": {"id": 1, "seasonTypes": [{"id": 1, "type": "dvd"}, {"id": 2, "type": "official"}]},
        "episode_orders": {"dvd": episodes, "official": [{"id": 1, "seasonNumber": 2, "number": 3}]},
        "episode_order_complete": {"dvd": true, "official": true}
    });
    writer.begin().unwrap();
    publish(&mut writer, &[("series:1", series, json!({}))]);
    writer.finish().unwrap();
    with_observations(url, |reader| {
        let root = "com.thetvdb://series/1".parse()?;
        let target = "episode".parse()?;
        let first = alignment::page(reader, &root, &target, None)?;
        assert_eq!(first.views.len(), 2);
        assert_eq!(first.views[0].context["order"], "official");
        assert_eq!(first.views[1].context["order"], "dvd");
        assert_eq!(first.rows[0].context["order"], "official");
        assert_eq!(first.rows[0].coordinates["season"], "2");
        assert!(first.next.is_none());

        let cursor = first.views[1].offset.to_string();
        let dvd = alignment::page(reader, &root, &target, Some(&cursor))?;
        assert_eq!(dvd.rows.len(), 1000);
        assert!(dvd.rows.iter().all(|row| row.context["order"] == "dvd"));
        let tail = alignment::page(reader, &root, &target, dvd.next.as_deref())?;
        assert_eq!(tail.rows.len(), 1);
        assert_eq!(tail.rows[0].coordinates["episode"], "1001");
        assert!(tail.next.is_none());
        Ok(())
    })
    .unwrap();
}

#[test]
fn verification_reports_duplicates_and_gaps_but_only_checks_the_start_of_a_tail() {
    install(&[source_tvdb::DEFINITION]);
    let db = Database::start();
    let url = db.url.as_str();
    let mut writer = PostgresStore::connect(url, "com.thetvdb", &["series"]).unwrap();
    writer.begin().unwrap();
    publish(
        &mut writer,
        &[
            (
                "series:1",
                json!({"series":{"id":1,"seasonTypes":[{"id":1,"type":"aired"}]},"episode_orders":{"aired":[{"id":1,"seasonNumber":1,"number":1},{"id":2,"seasonNumber":1,"number":1},{"id":3,"seasonNumber":2,"number":1},{"id":4,"seasonNumber":2,"number":3}]}}),
                json!({}),
            ),
            (
                "series:2",
                json!({"series":{"id":2,"seasonTypes":[{"id":1,"type":"aired"}]},"episode_orders":{"aired":[{"id":5,"seasonNumber":2,"number":1},{"id":6,"seasonNumber":2,"number":2}]}}),
                json!({}),
            ),
        ],
    );
    let assertion = |left, right| {
        parse_record(&format!("com.thetvdb://series/1 :: episode(order=aired,{left}) <=> com.thetvdb://series/2 :: episode(order=aired,{right})"), Default::default()).unwrap()
    };
    with_observations(url, |reader| {
        let duplicate = check(
            &assertion("season=1,episode=1", "season=2,episode=1"),
            reader,
        );
        assert_eq!(duplicate[0].kind, FindingKind::DuplicateCoordinate);
        let omitted = parse_record("com.thetvdb://series/1 :: episode(season=2, episode=1) <=> com.thetvdb://series/2 :: episode(order=aired, season=2, episode=1)", Default::default())?;
        let findings = check(&omitted, reader);
        assert_eq!(findings[0].kind, FindingKind::MissingDimension);
        let gap = check(
            &assertion("season=2,episode=1..3", "season=2,episode=1..2"),
            reader,
        );
        assert_eq!(gap[0].kind, FindingKind::MissingPosition);
        let tail = check(
            &assertion("season=2,episode=1..", "season=2,episode=1.."),
            reader,
        );
        assert_eq!(tail.len(), 1);
        assert_eq!(tail[0].kind, FindingKind::UnevenProgress);
        assert!(tail[0].informational());
        Ok(())
    })
    .unwrap();
}
