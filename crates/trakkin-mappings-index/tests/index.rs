mod support;

use std::fs;

use support::with_index;
use trakkin_mappings_corpus::{Corpus, testing::Repository};
use trakkin_mappings_index::{Browse, Index};
use trakkin_mappings_language::{Digest, parse};

const A: &str = "a://1 <=> b://1\n";
const B: &str = "a://2 => b://2\n";
const SHARD: &str = "mappings/a+b/12/3.trk";
const MOVED: &str = "mappings/a+b/ab/c.trk";

fn id(text: &str) -> Digest {
    parse(text).unwrap().records()[0].assertion_id()
}

#[test]
fn an_index_holds_one_revision_of_a_corpus() {
    with_index(async |index, pool| {
        let repo = Repository::example();
        repo.write(SHARD, A);
        let first = repo.commit();
        let mut corpus = Corpus::local(repo.git.clone(), "refs/heads/main", "example").unwrap();
        let base = corpus.refresh().unwrap();
        index.publish(&base).await.unwrap();
        Index::install(&pool).await.unwrap();
        index.publish(&base).await.unwrap();
        for (query, count) in [("b://1", 1), ("b://2", 0), (A, 1)] {
            let page = index
                .browse(
                    &Browse {
                        expected: Some(&first),
                        query,
                        ..Browse::default()
                    },
                    10,
                )
                .await
                .unwrap();
            assert_eq!(page.rows.len(), count, "{query}");
        }
        let detail = index.get(&id(A), Some(&first)).await.unwrap().1.unwrap();
        assert_eq!(
            detail.meaning,
            base.get(&id(A)).unwrap().evaluated().fingerprint()
        );

        fs::remove_file(repo.path(SHARD)).unwrap();
        repo.write(MOVED, B);
        let second = repo.commit();
        index.publish(&corpus.refresh().unwrap()).await.unwrap();
        let status = index.status().await.unwrap().unwrap();
        assert_eq!(status.instance, "example");
        assert_eq!(status.assertion_count, 1);
        assert_eq!(status.visible, Some(second.clone()));
        assert!(
            index
                .browse(
                    &Browse {
                        expected: Some(&first),
                        ..Browse::default()
                    },
                    10
                )
                .await
                .is_err()
        );
        assert!(index.get(&id(A), Some(&second)).await.unwrap().1.is_none());
        let moved = index.get(&id(B), Some(&second)).await.unwrap().1.unwrap();
        assert_eq!(moved.path, MOVED);
    });
}
