use anyhow::Result;
use sqlx::{PgPool, Postgres, QueryBuilder};
use trakkin_mappings_language::Digest;

pub(crate) async fn dismiss<'a>(
    pool: &PgPool,
    account: i64,
    versions: impl IntoIterator<Item = &'a Digest>,
) -> Result<()> {
    let versions = versions.into_iter().map(ToString::to_string);
    sqlx::query(
        "INSERT INTO mappings_web.dismissal (account, version)
         SELECT $1 AS account, version FROM unnest($2::text[]) AS version
         ON CONFLICT DO NOTHING",
    )
    .bind(account)
    .bind(versions.collect::<Vec<_>>())
    .execute(pool)
    .await?;
    Ok(())
}

/// Leaves out the versions in a column that an account dismissed.
pub(crate) fn hide_dismissed(sql: &mut QueryBuilder<Postgres>, account: i64, column: &str) {
    sql.push(" AND NOT EXISTS (SELECT 1 FROM mappings_web.dismissal d WHERE d.account = ")
        .push_bind(account)
        .push(" AND d.version = ")
        .push(column)
        .push(")");
}
