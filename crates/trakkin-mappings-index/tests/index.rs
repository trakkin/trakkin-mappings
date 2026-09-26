mod support;

use std::fs;

use support::with_index;
use trakkin_mappings_corpus::{Corpus, Location, testing::Repository};
use trakkin_mappings_index::{Browse, Error, Index};
use trakkin_mappings_language::{Digest, parse};

const A: &str = "a://1 <=> b://1\n";
const B: &str = "a://2 => b://2\n";
const SHARD: &str = "mappings/a+b/12/3.trk";
const MOVED: &str = "mappings/a+b/ab/c.trk";

fn id(text: &str) -> Digest {
    parse(text).unwrap().records()[0].assertion_id()
}

fn shard(records: &[&str]) -> String {
    let mut records = records.to_vec();
    records.sort_unstable_by_key(|s| id(s));
    records.join("\n")
}

#[test]
fn mapping_counts_follow_the_published_revision() {
    with_index(async |index, _| {
        let repo = Repository::example();
        repo.write(
            SHARD,
            shard(&[
                "a://9 :: episode(episode=2) <=> b://9\n",
                "# Different entries\na://8 !<=> b://8\n",
                "a://season :: episode(episode=1..12) <=> b://season :: episode(episode=1..12)\n",
                "# Disputed seventh episode\na://7 !<=> b://7\n",
            ]),
        );
        repo.write(
            "mappings/a/12/3.trk",
            "a://7 <=> a://season :: episode(episode=7)\n",
        );
        repo.write(
            "mappings/b/12/3.trk",
            "b://7 <=> b://season :: episode(episode=7)\n",
        );
        repo.commit();
        let mut corpus = Corpus::local(repo.git.clone(), "refs/heads/main", "example").unwrap();
        index
            .bind("example", &corpus.location(), false)
            .await
            .unwrap();
        index.refresh(&mut corpus, false).await.unwrap();
        let counts = index.mapping_counts().await.unwrap().unwrap();
        assert_eq!(counts.total, 6);
        assert_eq!(counts.by_source, [("a".into(), 5), ("b".into(), 5)].into());

        fs::remove_file(repo.path(SHARD)).unwrap();
        fs::remove_file(repo.path("mappings/b/12/3.trk")).unwrap();
        repo.commit();
        index.refresh(&mut corpus, false).await.unwrap();
        let counts = index.mapping_counts().await.unwrap().unwrap();
        assert_eq!(counts.total, 1);
        assert_eq!(counts.by_source, [("a".into(), 1)].into());
    });
}

#[test]
fn database_projection_is_revision_bound_and_preserves_last_valid_rows() {
    trakkin_mappings_source::registry::install(&[]);
    with_index(async |index, pool| {
        let repo = Repository::example();
        repo.write(SHARD, A);
        let first = repo.commit();
        let mut corpus = Corpus::local(repo.git.clone(), "refs/heads/main", "example").unwrap();
        let base = corpus.refresh().unwrap();
        assert!(matches!(
            index.observe("example", &first).await,
            Err(Error::Unbound)
        ));
        index
            .bind("example", &corpus.location(), false)
            .await
            .unwrap();
        Index::install(&pool).await.unwrap();
        index.publish(None, &base).await.unwrap();
        index.publish(None, &base).await.unwrap();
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
        let status = index.refresh(&mut corpus, false).await.unwrap();
        assert_eq!(status.instance, "example");
        assert_eq!(status.assertion_count, 1);
        assert_eq!(status.visible, Some(second.clone()));
        assert_eq!(status.observed, Some(second.clone()));
        assert_eq!(status.location, corpus.location());
        assert!(matches!(
            index.publish(Some(&base), &base).await,
            Err(Error::Conflict(_))
        ));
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

        repo.write(MOVED, "not a relationship\n");
        let invalid = repo.commit();
        assert!(index.refresh(&mut corpus, false).await.is_err());
        let status = index.status().await.unwrap().unwrap();
        assert_eq!(status.visible, Some(second.clone()));
        assert_eq!(status.observed, Some(invalid));

        let revised = format!("# Updated provenance\n{A}");
        repo.write(MOVED, shard(&[&revised, B]));
        let third = repo.commit();
        let status = index.refresh(&mut corpus, true).await.unwrap();
        assert_eq!(status.assertion_count, 2);
        let (_, row) = index.get(&id(A), Some(&third)).await.unwrap();
        assert_eq!(row.unwrap().source, revised);
    });
}

#[test]
fn an_index_stays_with_its_instance_and_moves_only_when_asked() {
    with_index(async |index, _| {
        let recorded = Location::new("https://example.invalid/mappings.git", "main").unwrap();
        let moved = Location::new("https://example.invalid/moved.git", "main").unwrap();
        index.bind("example", &recorded, false).await.unwrap();
        assert!(matches!(
            index.bind("example", &moved, false).await,
            Err(Error::Relocated { recorded: old, requested })
                if old == recorded && requested == moved
        ));
        assert!(index.bind("elsewhere", &moved, true).await.is_err());
        index.bind("example", &moved, true).await.unwrap();
        assert_eq!(index.status().await.unwrap().unwrap().location, moved);
    });
}
