use std::time::Instant;

use serde_json::json;
use trakkin_mappings_corpus::{Corpus, testing::Repository};
use trakkin_mappings_discovery::{
    Options, RuleSet, Sink,
    proposals::{Filter, Store},
    run,
};
use trakkin_mappings_source::{
    storage::{PostgresStore, catalog::Catalog, index_native},
    testing::{Database, publish, publish_source},
};

use super::{initialize_collection, publish_catalogs, rules};
use crate::RUNNER;

#[test]
#[ignore = "measure full, idle and incremental discovery; set TRAKKIN_TEST_DISCOVERY_PAIRS"]
fn independent_pair_costs() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let pairs = std::env::var("TRAKKIN_TEST_DISCOVERY_PAIRS")
        .map_or(50_000, |value| value.parse::<usize>().unwrap());
    assert!((1..=4_000_000).contains(&pairs));
    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    initialize_collection(&fixture);
    publish_catalogs(url);
    let start = Instant::now();
    let (left, right) = ("com.thetvdb", "org.themoviedb");
    for source in [left, right] {
        let mut store = PostgresStore::connect(url, source, &["movie"]).unwrap();
        store.begin().unwrap();
        for offset in (0..pairs).step_by(500) {
            let keys = (offset..pairs.min(offset + 500))
                .map(|i| format!("movie:{}", i + 100))
                .collect::<Vec<_>>();
            let records = keys.iter().enumerate().map(|(i, key)| {
                let id = offset + i + 100;
                let imdb = format!("tt{id:07}");
                let payload = if source == left {
                    json!({"id":id,"name":format!("Movie {id}"),"remoteIds":[{"sourceName":"IMDB","id":imdb}]})
                } else {
                    json!({"id":id,"title":format!("Film {id}"),"imdb_id":imdb})
                };
                (key.as_str(), payload, json!({}))
            }).collect::<Vec<_>>();
            publish(&mut store, &records);
        }
        store.finish().unwrap();
        index_native(url, source).unwrap();
    }
    eprintln!("catalog pairs={pairs} load={:?}", start.elapsed());
    let runtime = super::runtime();
    let pool = runtime.block_on(sqlx::PgPool::connect(url)).unwrap();
    let snapshot = Corpus::local_inferred(fixture.git.clone(), "refs/heads/main")
        .unwrap()
        .refresh()
        .unwrap();
    let measure = |label: &str, full| {
        let mut rules = RuleSet::load(&rules().join("discovery")).unwrap();
        rules.rebuild = full;
        let options = Options {
            job: None,
            rules: rules.into(),
            approval: None,
            resolutions: Default::default(),
            connections: 4.try_into().unwrap(),
        };
        let at = Instant::now();
        let report = runtime
            .block_on(run(
                &pool,
                url,
                snapshot.clone(),
                Sink::Propose,
                &options,
                |_| {},
            ))
            .unwrap();
        let elapsed = at.elapsed();
        let sources = runtime
            .block_on(Catalog::new(pool.clone()).sources())
            .unwrap();
        let store = Store::new(pool.clone());
        let start = Instant::now();
        let page = runtime
            .block_on(store.list(&report.base, Filter::default(), &sources, 36))
            .unwrap()
            .unwrap();
        let browse = start.elapsed();
        let queue: (i64, String) = runtime
            .block_on(
                sqlx::query_as(
                    "SELECT count(*) AS total, md5(string_agg(version, ',' ORDER BY id)) AS digest
                     FROM discovery.proposal",
                )
                .fetch_one(&pool),
            )
            .unwrap();
        assert_eq!(page.len(), (queue.0 as usize).min(36));
        eprintln!(
            "discovery {label} elapsed={elapsed:?} first_page={browse:?} items={} verified={} proposals={}",
            report.items, report.verified.checked, queue.0
        );
        assert_eq!(report.incremental, !full);
        (report.digest, queue, report.items)
    };
    let (initial, queued, total) = measure("initial", true);
    assert!(queued.0 >= pairs as i64);
    assert_eq!(measure("idle", false), (initial, queued.clone(), 0));
    publish_source(
        url,
        right,
        &["movie"],
        &[("movie:100", json!({"id":100,"title":"Film 100"}), json!({}))],
    );
    let (delta, changed, size) = measure("one-link-removed", false);
    assert_eq!(changed.0, queued.0 - 1);
    assert_eq!(size, 2);
    assert_eq!(measure("rebuild", true), (delta, changed, total));
}
