use std::time::Duration;

use sqlx::PgPool;

use super::{Account, hash, token};
use crate::{github::Identity, response::WebResult};

pub(super) const COOKIE: &str = "trakkin_session";
pub(super) const LIFETIME: Duration = Duration::from_secs(7 * 24 * 60 * 60);

#[derive(sqlx::FromRow)]
struct Stored {
    id: i64,
    login: String,
    csrf: String,
}

pub(super) async fn resolve(pool: &PgPool, session: String) -> WebResult<Option<Account>> {
    let stored: Option<Stored> = sqlx::query_as(
        r#"
SELECT
    account.id,
    account.login,
    session.csrf
FROM mappings_web.session
INNER JOIN mappings_web.account ON session.account = account.id
WHERE session.hash = $1 AND session.expires_at > now()
"#,
    )
    .bind(&session)
    .fetch_optional(pool)
    .await?;
    Ok(stored.map(|stored| Account {
        id: stored.id,
        login: stored.login,
        csrf: stored.csrf,
        session,
    }))
}

pub(super) async fn start(
    pool: &PgPool,
    replaced: Option<&str>,
    identity: &Identity,
) -> WebResult<String> {
    let secret = token()?;
    let mut transaction = pool.begin().await?;
    sqlx::query(
        r#"
INSERT INTO mappings_web.account (id, login) VALUES ($1, $2)
ON CONFLICT (id) DO UPDATE SET login = excluded.login
"#,
    )
    .bind(identity.id)
    .bind(&identity.login)
    .execute(&mut *transaction)
    .await?;
    sqlx::query("DELETE FROM mappings_web.session WHERE expires_at <= now() OR hash = $1")
        .bind(replaced)
        .execute(&mut *transaction)
        .await?;
    sqlx::query(
        r#"
INSERT INTO mappings_web.session (hash, account, csrf, expires_at)
VALUES ($1, $2, $3, now() + $4)
"#,
    )
    .bind(hash(&secret))
    .bind(identity.id)
    .bind(token()?)
    .bind(LIFETIME)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(secret)
}

pub(super) async fn end(pool: &PgPool, session: &str) -> WebResult<()> {
    sqlx::query("DELETE FROM mappings_web.session WHERE hash = $1")
        .bind(session)
        .execute(pool)
        .await?;
    Ok(())
}
