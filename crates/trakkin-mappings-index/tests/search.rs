mod support;

use sqlx::PgPool;
use support::with_index;
use trakkin_mappings_index::{Browse, Index};
use trakkin_mappings_language::{Digest, EVALUATION_REVISION};

fn id(number: u32) -> Digest {
    format!("sha256:{number:064x}").parse().unwrap()
}

async fn seed(pool: &PgPool, count: i32) {
    trakkin_mappings_source::storage::install(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO corpus.state (
             instance, repository, branch, evaluator, visible, generation
         ) VALUES ('test', 'https://example.org/test', 'main', $1, repeat('a', 40), 1)",
    )
    .bind(EVALUATION_REVISION)
    .execute(pool)
    .await
    .unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(
        "CREATE TEMP TABLE fixture ON COMMIT DROP AS
        SELECT i, 'sha256:' || lpad(to_hex(i), 64, '0') AS id, 'media:' || i AS key
        FROM generate_series(1, $1::int) i",
    )
    .bind(count)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::raw_sql(r#"
INSERT INTO corpus.assertion (
    generation, id, record_token, meaning, path, source, payload, statement, authored_statement,
    operator, mode, left_sources, right_sources, shapes, targets
)
SELECT 1, id, '', '', '', '', '', CASE WHEN i = 4 THEN 'sparse' ELSE '' END,
       'a://media/' || i || ' <=> b://media/' || i, '<=>', 'collective', '{a}', '{b}', '{direct}', '{}'
FROM fixture;
INSERT INTO ingestion.sources (source, revision) VALUES ('a', 1), ('b', 1);
INSERT INTO ingestion.payloads (source, hash, raw_size, payload)
SELECT source, sha256('{}'), 2, '{}' FROM ingestion.sources;
INSERT INTO ingestion.records (source, key, revision, hash, deleted, metadata)
SELECT source, key, 1, sha256('{}'), FALSE, '{}' FROM ingestion.sources CROSS JOIN fixture;
INSERT INTO ingestion.projections (source, key, revision, document, state, search_terms, fields)
SELECT source, key, 1,
       convert_to(json_build_object(
           'reference', ingestion.native_reference(source, key),
           'revision', 1,
           'state', 'present'
       )::text, 'UTF8'),
       'present', strip(to_tsvector('simple', CASE WHEN i IN (2, 4, 6) THEN 'common sparse' ELSE 'common' END)),
       '{}'
FROM ingestion.sources CROSS JOIN fixture;
INSERT INTO corpus.native_reference (generation, id, reference, reference_hash, native_key_hash, native_leaf_hash, authored, whole)
SELECT 1, id, reference, 'sha256:' || encode(sha256(convert_to(reference, 'UTF8')), 'hex'),
       '', 'sha256:' || encode(sha256(convert_to(i::text, 'UTF8')), 'hex'),
       NOT (source = 'b' AND i = 4), i % 2 = 0
FROM fixture JOIN ingestion.native_projection USING (key);
INSERT INTO corpus.native_reference (
    generation, reference, reference_hash, native_key_hash, native_leaf_hash, authored, whole, id
)
SELECT generation, reference, reference_hash, native_key_hash, native_leaf_hash, authored, whole,
       (SELECT id FROM fixture WHERE i = 1)
FROM corpus.native_reference WHERE reference = 'a://media/2';
"#).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
}

async fn ids(index: &Index, search: Browse<'_>, limit: u32) -> (Vec<Digest>, Option<Digest>) {
    let page = index.browse(&search, limit).await.unwrap();
    (page.rows.into_iter().map(|r| r.id).collect(), page.next)
}

#[test]
fn titles_page_without_duplicate_hits() {
    with_index(async |index, pool| {
        seed(&pool, 7).await;
        let sources = ["a".to_owned(), "b".to_owned()];
        let search = |after| Browse {
            query: "sparse",
            public_sources: &sources,
            after,
            ..Browse::default()
        };
        let (first, next) = ids(&index, search(None), 2).await;
        assert_eq!(first, [id(1), id(2)]);
        assert_eq!(next, Some(id(2)));
        assert_eq!(
            ids(&index, search(next.as_ref()), 2).await,
            (vec![id(4), id(6)], None)
        );
        for (root_only, expected) in [
            (false, vec![id(2), id(4), id(6)]),
            (true, vec![id(2), id(6)]),
        ] {
            let search = Browse {
                query: "sparse",
                public_sources: &sources[1..],
                root_only,
                ..Browse::default()
            };
            assert_eq!(ids(&index, search, 5).await, (expected, None));
        }
        assert_eq!(
            ids(
                &index,
                Browse {
                    query: "6",
                    ..Browse::default()
                },
                3
            )
            .await,
            (vec![id(6)], None)
        );
    });
}
