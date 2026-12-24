mod support;

use std::fs;

use support::with_index;
use trakkin_mappings_corpus::{
    Agreement, Corpus, Error,
    testing::{MANIFEST, Repository},
};
use trakkin_mappings_index::{Index, PartlyMapped, Span};
use trakkin_mappings_language::{Digest, Interval, contradicts, evaluate, parse};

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

async fn mapped(index: &Index) -> Vec<String> {
    let references = ["a://1", "b://1", "a://2", "b://2"].map(|value| value.parse().unwrap());
    index
        .mapped_sources(&references)
        .await
        .unwrap()
        .into_keys()
        .collect()
}

#[test]
fn connections_follow_positions_through_one_other_entry() {
    with_index(async |index, _| {
        let repo = Repository::example();
        repo.write("manifest.toml", format!("{MANIFEST}c = {{}}\n"));
        repo.write(
            SHARD,
            shard(&[
                "a://1 :: episode(episode=1..12) <=> b://1 :: episode(episode=5..16, season=2)\n",
                "a://2 <=> b://1 :: episode(episode=1, season=0)\n",
                "# Different entries\na://1 !<=> b://2\n",
            ]),
        );
        repo.write(
            "mappings/b+c/12/3.trk",
            shard(&[
                "b://1 :: episode(episode=1..8, season=2) <=> c://1 :: episode(episode=1..8)\n",
                "b://1 :: episode(episode=9.., season=2) <=> c://2 :: episode(episode=1..)\n",
                "b://2 <=> c://1\n",
            ]),
        );
        repo.write(
            "mappings/a/12/3.trk",
            "a://1 <=> a://9 :: episode(episode=7)\n",
        );
        let revision = repo.commit();
        let mut corpus = Corpus::local(repo.git.clone(), "refs/heads/main", "example").unwrap();
        let plan = corpus.compact_revision(None, None).unwrap();
        index
            .bind("example", &corpus.location(), false)
            .await
            .unwrap();
        index.rebuild_compact(&corpus, &plan, None).await.unwrap();

        let sources = index
            .mapped_sources(
                &["a://1", "a://9", "b://1", "b://2", "c://1"].map(|key| key.parse().unwrap()),
            )
            .await
            .unwrap();
        let expected = [
            ("a://1", vec!["b"]),
            ("b://1", vec!["a", "c"]),
            ("b://2", vec!["c"]),
            ("c://1", vec!["b"]),
        ];
        assert_eq!(
            sources,
            expected
                .map(|(key, sources)| (key.into(), sources.into_iter().map(Into::into).collect()))
                .into()
        );

        let connections = index
            .connections(&["a://1".parse().unwrap()], Some(&revision))
            .await
            .unwrap()
            .into_values()
            .flatten()
            .collect::<Vec<_>>();
        let bounds = |interval: &Interval| {
            let upper = interval.upper.as_ref().map(ToString::to_string);
            format!("{}..{}", interval.lower, upper.unwrap_or_default())
        };
        let mut found = connections
            .iter()
            .map(|connection| {
                let Span::Positional(fragment) = &connection.span else {
                    panic!("positional mappings stay positional");
                };
                (
                    connection.reference.as_str(),
                    connection.via.as_ref().map(|via| via.as_str()),
                    bounds(&fragment.origin),
                    bounds(&fragment.target),
                )
            })
            .collect::<Vec<_>>();
        found.sort_unstable();
        assert_eq!(
            found,
            [
                ("a://9", None, "0..1".into(), "7..8".into()),
                ("b://1", None, "1..13".into(), "5..17".into()),
                ("c://1", Some("b://1"), "1..5".into(), "5..9".into()),
                ("c://2", Some("b://1"), "5..13".into(), "1..9".into()),
            ]
        );
    });
}

#[test]
fn status_reports_the_agreement_of_the_visible_revision() {
    trakkin_mappings_source::registry::install(&[]);
    with_index(async |index, _| {
        let repo = Repository::example();
        repo.write(SHARD, A);
        let first = repo.commit();
        let mut corpus = Corpus::local(repo.git.clone(), "refs/heads/main", "example").unwrap();
        corpus.refresh().unwrap();
        index
            .bind("example", &corpus.location(), false)
            .await
            .unwrap();
        let initial = corpus.compact_revision(None, None).unwrap();
        index
            .rebuild_compact(&corpus, &initial, None)
            .await
            .unwrap();
        assert_eq!(index.status().await.unwrap().unwrap().agreement, None);

        let agreement =
            "agreement = { title = 'Terms', url = 'https://example.invalid/CLA.md' }\n[namespaces]";
        repo.write("manifest.toml", MANIFEST.replace("[namespaces]", agreement));
        let declared = repo.commit();
        corpus.refresh().unwrap();
        let full = corpus.compact_revision(Some(&first), None).unwrap();
        assert!(full.is_full());
        index
            .rebuild_compact(&corpus, &full, Some(&first))
            .await
            .unwrap();

        repo.write(MOVED, B);
        let extended = repo.commit();
        corpus.refresh().unwrap();
        let delta = corpus.compact_revision(Some(&declared), None).unwrap();
        assert!(!delta.is_full());
        index.publish_compact(&corpus, &delta).await.unwrap();
        let status = index.status().await.unwrap().unwrap();
        assert_eq!(status.visible, Some(extended));
        assert_eq!(
            status.agreement,
            Some(Agreement {
                title: "Terms".into(),
                url: "https://example.invalid/CLA.md".into(),
            })
        );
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
            Err(trakkin_mappings_index::Error::Unbound)
        ));
        index
            .bind("example", &corpus.location(), false)
            .await
            .unwrap();
        index.observe("example", &first).await.unwrap();
        Index::install(&pool).await.unwrap();
        let initial = corpus.compact_revision(None, None).unwrap();
        index
            .rebuild_compact(&corpus, &initial, None)
            .await
            .unwrap();
        index
            .rebuild_compact(&corpus, &initial, None)
            .await
            .unwrap();
        assert_eq!(mapped(&index).await, ["a://1", "b://1"]);
        let detail = index.get(&id(A), Some(&first)).await.unwrap().1.unwrap();
        assert_eq!(
            detail.meaning,
            base.get(&id(A)).unwrap().evaluated().fingerprint()
        );
        assert_eq!(
            index.record_sources(&[id(A), id(B)]).await.unwrap(),
            [(id(A), detail.source)].into()
        );

        fs::remove_file(repo.path(SHARD)).unwrap();
        repo.write(MOVED, B);
        let second = repo.commit();
        corpus.refresh().unwrap();
        index.observe("example", &second).await.unwrap();
        assert!(index.publish_compact(&corpus, &initial).await.is_err());
        assert_eq!(
            index.status().await.unwrap().unwrap().visible,
            Some(first.clone())
        );
        let delta = corpus.compact_revision(Some(base.commit()), None).unwrap();
        index.publish_compact(&corpus, &delta).await.unwrap();
        assert!(index.get(&id(A), Some(&first)).await.is_err());
        assert!(index.get(&id(A), Some(&second)).await.unwrap().1.is_none());
        assert_eq!(
            index
                .get(&id(B), Some(&second))
                .await
                .unwrap()
                .1
                .unwrap()
                .path,
            MOVED
        );
        assert!(
            index.observe("elsewhere", &second).await.is_err(),
            "the index stays bound to the instance it was first written with"
        );
        let status = index.status().await.unwrap().unwrap();
        assert_eq!(status.instance, "example");
        assert_eq!(status.assertion_count, 1);
        assert_eq!(status.visible, Some(second.clone()));
        assert_eq!(status.observed, Some(second.clone()));
        assert_eq!(status.location, corpus.location());
        let moved =
            trakkin_mappings_corpus::Location::new("https://example.invalid/moved.git", "main")
                .unwrap();
        assert!(matches!(
            index.bind("example", &moved, false).await,
            Err(trakkin_mappings_index::Error::Relocated { recorded, requested })
                if recorded == corpus.location() && requested == moved
        ));
        assert!(index.bind("elsewhere", &moved, true).await.is_err());
        index.bind("example", &moved, true).await.unwrap();
        let status = index.status().await.unwrap().unwrap();
        assert_eq!(status.location, moved);
        assert_eq!(status.visible, Some(second.clone()));
        index
            .bind("example", &corpus.location(), true)
            .await
            .unwrap();
        repo.write(MOVED, shard(&[A, B]));
        let third = repo.commit();
        let third_plan = corpus.compact_revision(None, None).unwrap();
        let job = index
            .stage_rebuild(&third_plan, Some(&second))
            .await
            .unwrap();
        assert!(
            !index
                .rebuild_step(&corpus, &third_plan, &job)
                .await
                .unwrap()
        );
        assert_eq!(
            index.retire().await.unwrap(),
            0,
            "staging rows must not be retired"
        );
        let restarted = Index::new(pool.clone());
        let staged = restarted.staged_rebuild().await.unwrap().unwrap();
        assert_eq!(staged.target(), &third);
        assert_eq!(staged.expected(), Some(&second));
        assert_eq!(mapped(&restarted).await, ["a://2", "b://2"]);
        let counts = restarted.mapping_counts().await.unwrap().unwrap();
        assert_eq!(counts.total, 1);
        assert_eq!(counts.by_source, [("a".into(), 1), ("b".into(), 1)].into());
        assert!(
            restarted
                .rebuild_step(&corpus, &third_plan, &staged)
                .await
                .unwrap()
        );
        assert!(
            index
                .rebuild_step(&corpus, &third_plan, &job)
                .await
                .unwrap()
        );
        assert!(restarted.staged_rebuild().await.unwrap().is_none());
        let counts = restarted.mapping_counts().await.unwrap().unwrap();
        assert_eq!(counts.total, 2);
        assert_eq!(counts.by_source, [("a".into(), 2), ("b".into(), 2)].into());
        assert_eq!(
            mapped(&restarted).await,
            ["a://1", "a://2", "b://1", "b://2"]
        );
        assert_eq!(restarted.retire().await.unwrap(), 1);
        assert_eq!(restarted.retire().await.unwrap(), 0);
        let cancelled = restarted
            .stage_rebuild(&third_plan, Some(&third))
            .await
            .unwrap();
        assert!(
            !restarted
                .rebuild_step(&corpus, &third_plan, &cancelled)
                .await
                .unwrap()
        );
        restarted.cancel_rebuild(&cancelled).await.unwrap();
        assert!(
            restarted
                .rebuild_step(&corpus, &third_plan, &cancelled)
                .await
                .is_err()
        );
        assert_eq!(restarted.retire().await.unwrap(), 2);
        assert_eq!(mapped(&restarted).await.len(), 4);

        let revised_a = format!("# Updated provenance\n{A}");
        repo.write(MOVED, shard(&[&revised_a, B]));
        let fourth = repo.commit();
        let fourth_plan = corpus.compact_revision(None, None).unwrap();
        let superseded = restarted
            .stage_rebuild(&fourth_plan, Some(&third))
            .await
            .unwrap();
        restarted
            .rebuild_step(&corpus, &fourth_plan, &superseded)
            .await
            .unwrap();
        let delta = corpus.compact_revision(Some(&third), None).unwrap();
        restarted.publish_compact(&corpus, &delta).await.unwrap();
        assert!(matches!(
            restarted
                .rebuild_step(&corpus, &fourth_plan, &superseded)
                .await,
            Err(trakkin_mappings_index::Error::Rebuild(_))
        ));
        restarted.cancel_rebuild(&superseded).await.unwrap();
        assert_eq!(restarted.retire().await.unwrap(), 2);
        let (_, revised) = restarted.get(&id(A), Some(&fourth)).await.unwrap();
        assert_eq!(revised.unwrap().source, revised_a);
    });
}

#[test]
fn partly_mapped_pairs_last_until_their_mappings_change() {
    trakkin_mappings_source::registry::install(&[]);
    with_index(async |index, pool| {
        let repo = Repository::example();
        let first = "a://1 :: episode(episode=1) <=> b://1 :: episode(episode=1)\n";
        let second = "a://2 :: episode(episode=1) <=> b://2 :: episode(episode=1)\n";
        repo.write(SHARD, shard(&[first, second, "a://3 <=> b://3\n"]));
        let base = repo.commit();
        let mut corpus = Corpus::local(repo.git.clone(), "refs/heads/main", "example").unwrap();
        let location = corpus.location();
        index.bind("example", &location, false).await.unwrap();
        let plan = corpus.compact_revision(None, None).unwrap();
        index.rebuild_compact(&corpus, &plan, None).await.unwrap();

        let pairs = index.pairs_mapped_by_position().await.unwrap();
        assert_eq!(
            pairs,
            [["a://1", "b://1"], ["a://2", "b://2"]]
                .map(|pair| pair.map(|key| key.parse().unwrap()))
        );
        let pairs = pairs.into_iter().map(|[left, right]| PartlyMapped {
            version: id(A),
            left,
            right,
            details: (),
        });
        index
            .replace_partly_mapped(&pairs.collect::<Vec<_>>())
            .await
            .unwrap();
        let more = "a://9 :: episode(episode=1) <=> b://2 :: episode(episode=2)\n";
        repo.write(MOVED, more);
        repo.commit();
        let delta = corpus.compact_revision(Some(&base), None).unwrap();
        index.publish_compact(&corpus, &delta).await.unwrap();
        let left: Vec<String> =
            sqlx::query_scalar("SELECT left_reference FROM corpus.partly_mapped")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(left, ["a://1"]);
    });
}

#[test]
fn compact_metadata_delta_keeps_the_exact_meaning_and_fences_stale_rows() {
    let repo = Repository::example();
    let denial = "# Different content\na://3 !<=> b://3\n";
    repo.write(SHARD, shard(&[A, denial]));
    let base = repo.commit();
    let mut existing = Corpus::local(repo.git.clone(), "refs/heads/main", "example").unwrap();
    existing.refresh().unwrap();
    with_index(async |index, pool| {
        index
            .bind("example", &existing.location(), false)
            .await
            .unwrap();
        let projection = existing.compact_revision(None, None).unwrap();
        index
            .rebuild_compact(&existing, &projection, None)
            .await
            .unwrap();
        let id = id(A);
        let old = index.get(&id, Some(&base)).await.unwrap().1.unwrap();

        let updated = format!("# Updated citation\n{A}");
        repo.write(SHARD, shard(&[&updated, denial]));
        let target = repo.commit();
        let mut cold = Corpus::local(repo.git.clone(), "refs/heads/main", "example").unwrap();
        let delta = cold.compact_revision(Some(&base), None).unwrap();
        assert!(cold.visible().is_none());

        sqlx::query("UPDATE corpus.assertion SET record_token = 'unexpected' WHERE id = $1")
            .bind(id.to_string())
            .execute(&pool)
            .await
            .unwrap();
        assert!(index.publish_compact(&cold, &delta).await.is_err());
        assert_eq!(
            index.status().await.unwrap().unwrap().visible.as_ref(),
            Some(&base)
        );

        sqlx::query("UPDATE corpus.assertion SET record_token = $2 WHERE id = $1")
            .bind(id.to_string())
            .bind(old.record_token.to_string())
            .execute(&pool)
            .await
            .unwrap();
        index.publish_compact(&cold, &delta).await.unwrap();
        let new = index.get(&id, Some(&target)).await.unwrap().1.unwrap();
        assert_eq!(new.source, updated);
        assert_ne!(old.record_token, new.record_token);
        assert_eq!(old.meaning, new.meaning);
        assert_eq!(old.payload, new.payload);

        repo.write(SHARD, shard(&[B, denial]));
        repo.commit();
        assert_eq!(
            cold.compact_revision(Some(&target), None)
                .unwrap()
                .changed_ids()
                .unwrap()
                .len(),
            2
        );

        repo.write(SHARD, shard(&[&updated, "a://3 !<=> b://3\n"]));
        repo.commit();
        assert!(matches!(
            cold.compact_revision(Some(&target), None),
            Err(Error::Language { .. })
        ));
        assert_eq!(
            index.status().await.unwrap().unwrap().visible.as_ref(),
            Some(&target)
        );
    });
}

#[test]
fn compact_publication_checks_contradictions_across_shards_and_rolls_back() {
    let repo = Repository::example();
    repo.write(SHARD, A);
    let first = repo.commit();
    let mut corpus = Corpus::local(repo.git.clone(), "refs/heads/main", "example").unwrap();
    let initial = corpus.compact_revision(None, None).unwrap();
    with_index(async |index, _| {
        index
            .bind("example", &corpus.location(), false)
            .await
            .unwrap();
        index
            .rebuild_compact(&corpus, &initial, None)
            .await
            .unwrap();
        repo.write(MOVED, "# Denies the reviewed direction\nb://1 !=> a://1\n");
        repo.commit();
        let bad = corpus.compact_revision(Some(&first), None).unwrap();
        assert!(
            matches!(index.publish_compact(&corpus, &bad).await, Err(trakkin_mappings_index::Error::Invalid(message)) if message.contains("contradiction"))
        );
        assert_eq!(
            index.status().await.unwrap().unwrap().visible,
            Some(first.clone())
        );
        let bad_full = corpus.compact_revision(None, None).unwrap();
        assert!(
            matches!(index.rebuild_compact(&corpus, &bad_full, Some(&first)).await, Err(trakkin_mappings_index::Error::Invalid(message)) if message.contains("contradiction"))
        );
        assert_eq!(index.status().await.unwrap().unwrap().visible, Some(first));
    });
}

#[test]
fn compact_contradiction_postings_agree_with_all_pairs() {
    let positives = [
        A,
        "a://1 => b://2\n",
        "a://2 => b://1\n",
        "a://3 @2 <=> [b://3, b://4]\n",
        "{a://4, a://5} <=> {b://5, b://6}\n",
    ];
    let cases = [
        ("a://1 !<=> b://1", true),
        ("b://1 !=> a://1", true),
        ("a://1 !<=> b://2", false),
        ("b://1 !=> a://2", false),
        ("a://2 !=> b://2", false),
        ("a://3 @slice(1/2..1) !=> b://4", true),
        ("a://3 @slice(1/2..1) !=> b://3", false),
        ("{b://5, b://6} !=> {a://5, a://4}", true),
        ("{a://4} !=> {b://5}", false),
    ];
    let evaluate_record = |text: &str| {
        evaluate(
            &parse(text).unwrap().records()[0],
            &mut trakkin_mappings_language::EvaluationBudget::default(),
        )
        .unwrap()
    };
    let oracle: Vec<_> = positives.iter().map(|text| evaluate_record(text)).collect();
    let repo = Repository::example();
    repo.write(SHARD, shard(&positives));
    let base = repo.commit();
    let mut corpus = Corpus::local(repo.git.clone(), "refs/heads/main", "example").unwrap();
    let initial = corpus.compact_revision(None, None).unwrap();
    with_index(async |index, _| {
        index
            .bind("example", &corpus.location(), false)
            .await
            .unwrap();
        index
            .rebuild_compact(&corpus, &initial, None)
            .await
            .unwrap();
        let mut visible = base;
        for (case, expected) in cases {
            let dsl = format!("# Deliberate review case\n{case}\n");
            let denied = evaluate_record(&dsl);
            assert_eq!(
                oracle.iter().any(|known| contradicts(known, &denied)),
                expected,
                "{case}"
            );
            repo.write(MOVED, &dsl);
            let target = repo.commit();
            let delta = corpus.compact_revision(Some(&visible), None).unwrap();
            let result = index.publish_compact(&corpus, &delta).await;
            if expected {
                assert!(
                    matches!(result, Err(trakkin_mappings_index::Error::Invalid(message)) if message.contains("contradiction")),
                    "{case}"
                );
            } else {
                result.unwrap_or_else(|error| panic!("{case}: {error}"));
                visible = target;
            }
            assert_eq!(
                index.status().await.unwrap().unwrap().visible.as_ref(),
                Some(&visible)
            );
        }
    });
}
