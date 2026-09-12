mod support;

use sqlx::PgPool;
use support::with_index;
use trakkin_mappings_index::{Browse, Index};
use trakkin_mappings_language::{Digest, EVALUATION_REVISION};

fn id(number: u32) -> Digest {
    format!("sha256:{number:064x}").parse().unwrap()
}

async fn seed(pool: &PgPool, count: i32) {
    sqlx::query(
        "INSERT INTO corpus.state (
             instance, repository, branch, evaluator, visible
         ) VALUES ('test', 'https://example.org/test', 'main', $1, repeat('a', 40))",
    )
    .bind(EVALUATION_REVISION)
    .execute(pool)
    .await
    .unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(
        "CREATE TEMP TABLE fixture ON COMMIT DROP AS
        SELECT i, 'sha256:' || lpad(to_hex(i), 64, '0') AS id
        FROM generate_series(1, $1::int) i",
    )
    .bind(count)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::raw_sql(r#"
INSERT INTO corpus.assertion (
    id, record_token, meaning, path, source, payload, statement, authored_statement,
    operator, mode, shapes
)
SELECT id, '', '', '', '', '', CASE WHEN i IN (2, 4, 6) THEN 'common sparse' ELSE 'common' END,
       'a://media/' || i || ' <=> b://media/' || i, '<=>', 'collective', '{direct}'
FROM fixture;
INSERT INTO corpus.native_reference (id, reference, reference_hash, native_key_hash, native_leaf_hash)
SELECT id, 'a://media/' || i, 'sha256:' || encode(sha256(convert_to('a://media/' || i, 'UTF8')), 'hex'),
       '', 'sha256:' || encode(sha256(convert_to(i::text, 'UTF8')), 'hex')
FROM fixture;
"#).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
}

async fn ids(index: &Index, search: Browse<'_>, limit: u32) -> (Vec<Digest>, Option<Digest>) {
    let page = index.browse(&search, limit).await.unwrap();
    (page.rows.into_iter().map(|r| r.id).collect(), page.next)
}

#[test]
fn text_and_native_ids_find_mappings_in_pages() {
    with_index(async |index, pool| {
        seed(&pool, 7).await;
        let search = |query, after| Browse {
            query,
            after,
            ..Browse::default()
        };
        let (first, next) = ids(&index, search("sparse", None), 2).await;
        assert_eq!(first, [id(2), id(4)]);
        assert_eq!(next, Some(id(4)));
        assert_eq!(
            ids(&index, search("sparse", next.as_ref()), 2).await,
            (vec![id(6)], None)
        );
        for query in ["6", "a://media/6"] {
            assert_eq!(
                ids(&index, search(query, None), 3).await,
                (vec![id(6)], None)
            );
        }
    });
}
