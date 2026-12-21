use std::{
    collections::BTreeSet,
    fs,
    ops::Range,
    path::Path,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use trakkin_mappings_corpus::{Corpus, GitRepository};
use trakkin_mappings_discovery::{Options, RuleSet, Sink, run};
use trakkin_mappings_source::{storage::rebuild_native, testing::publish_source};

use super::rules;

pub(super) fn versions(url: &str) -> BTreeSet<String> {
    super::runtime().block_on(async {
        let pool = sqlx::PgPool::connect(url).await.unwrap();
        sqlx::query_scalar("SELECT version FROM discovery.proposal")
            .fetch_all(&pool)
            .await
            .unwrap()
            .into_iter()
            .collect()
    })
}

pub(super) fn verify(
    directory: &Path,
    url: &str,
    runtime: &tokio::runtime::Runtime,
    pool: &sqlx::PgPool,
    measure: bool,
) {
    let mut review =
        Corpus::local_inferred(GitRepository::open(directory).unwrap(), "refs/heads/main").unwrap();
    let snapshot = review.refresh().unwrap();
    let propose = |connections: usize| {
        let options = Options {
            job: None,
            approval: None,
            resolutions: Default::default(),
            connections: connections.try_into().unwrap(),
            rules: std::sync::Arc::new(RuleSet::load(&rules().join("discovery")).unwrap()),
        };
        let start = Instant::now();
        let report = runtime.block_on(async {
            tokio::time::timeout(
                Duration::from_secs(10),
                run(pool, url, snapshot.clone(), Sink::Propose, &options, |_| {}),
            )
            .await
            .unwrap()
            .unwrap()
        });
        if measure {
            let rss = fs::read_to_string("/proc/self/status").unwrap_or_default();
            let peak = rss
                .lines()
                .find(|line| line.starts_with("VmHWM:"))
                .unwrap_or_default();
            eprintln!(
                "discovery time={:?} {peak} items={} add={} withdraw={} deferred={} verification={} rules={}",
                start.elapsed(),
                report.items,
                report.add,
                report.withdraw,
                report.deferred,
                json!(report.verified),
                json!(report.rules)
            );
        }
        report
    };

    let report = propose(1);
    let original_queue = versions(url);
    assert!(report.identifiers_rebuilt);
    assert!(report.commit.is_none());
    assert_eq!(report.add, original_queue.len());
    assert!(
        report
            .accepted
            .values()
            .all(|accepted| accepted.previous == Some(0))
    );

    let parallel = propose(4);
    assert!(!parallel.identifiers_rebuilt);
    assert_eq!(parallel.identifier_pairs_refreshed, Some(0));
    assert!(parallel.incremental);
    assert_eq!(parallel.items, 0);
    assert_eq!(parallel.verified.checked, 0);
    assert_eq!(parallel.add, 0);
    assert!(parallel.changes.is_empty());
    assert_eq!(original_queue, versions(url));
    assert_eq!(report.digest, parallel.digest);
    assert_eq!(report.verified.cached, report.verified.checked);
    if !measure {
        return;
    }

    let tmdb = "org.themoviedb";
    let tvdb = "com.thetvdb";
    movies(
        url,
        tmdb,
        8..9,
        |id| json!({"id": id, "title": "Another title", "imdb_id": "tt0000009"}),
    );
    let renamed = propose(1);
    assert_eq!(renamed.digest, report.digest);
    let after_rename = versions(url);
    assert_eq!(after_rename.len(), original_queue.len());

    movies(
        url,
        tmdb,
        100..112,
        |id| json!({"id": id, "title": "Collision", "imdb_id": "tt1111111"}),
    );
    movies(url, tvdb, 100..112, |id| {
        json!({
            "id": id,
            "name": "Collision",
            "remoteIds": [{"sourceName": "IMDB", "id": "tt1111111"}]
        })
    });
    let contested = propose(1);
    assert_eq!(contested.add, 0);
    let for_review = versions(url);
    assert!(for_review.len() > after_rename.len());
    assert!(after_rename.is_subset(&for_review));

    movies(
        url,
        tmdb,
        200..208,
        |id| json!({"id": id, "title": "Same Franchise", "release_date": "2001-01-01"}),
    );
    movies(
        url,
        tvdb,
        200..208,
        |id| json!({"id": id, "name": "Same Franchise", "firstAired": "2001-01-01"}),
    );
    let incremental = propose(1);
    assert_eq!(incremental.add, 0);
    let incremental_queue = versions(url);
    assert!(for_review.is_subset(&incremental_queue));

    runtime
        .block_on(sqlx::query("DELETE FROM discovery.cache").execute(pool))
        .unwrap();
    for namespace in [tvdb, tmdb, "net.myanimelist", "co.anilist"] {
        rebuild_native(url, namespace).unwrap();
    }
    let rebuilt = propose(4);
    assert!(incremental.incremental);
    assert!(!rebuilt.incremental);
    assert!(incremental.items < rebuilt.items);
    assert_eq!(incremental.digest, rebuilt.digest);
    assert_eq!(versions(url), incremental_queue);
}

fn movies(url: &str, source: &str, ids: Range<u32>, movie: impl Fn(u32) -> Value) {
    let keys: Vec<_> = ids.map(|id| (id, format!("movie:{id}"))).collect();
    let records: Vec<_> = keys
        .iter()
        .map(|(id, key)| (key.as_str(), movie(*id), json!({})))
        .collect();
    publish_source(url, source, &["movie"], &records);
}
