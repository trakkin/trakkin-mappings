use std::{collections::BTreeSet, path::Path, time::Duration};

use trakkin_mappings_corpus::{Corpus, GitRepository};
use trakkin_mappings_discovery::{Options, RuleSet, Sink, run};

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
        runtime.block_on(async {
            tokio::time::timeout(
                Duration::from_secs(10),
                run(pool, url, snapshot.clone(), Sink::Propose, &options, |_| {}),
            )
            .await
            .unwrap()
            .unwrap()
        })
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
}
