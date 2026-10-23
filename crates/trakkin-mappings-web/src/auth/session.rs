use std::time::Duration;

use sqlx::PgPool;

use super::{Account, Admins, Role, hash, oauth::OAuth, seal::Seal, token};
use crate::{
    github::{Api, ApiError, Identity},
    response::WebResult,
};

pub(super) const COOKIE: &str = "trakkin_session";
pub(super) const LIFETIME: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const ROLE_LIFETIME: Duration = Duration::from_secs(60 * 60);
const ROLE_RETRY: Duration = Duration::from_secs(5 * 60);

#[derive(sqlx::FromRow)]
struct Stored {
    id: i64,
    login: String,
    role: Role,
    csrf: String,
    refresh_due: bool,
}

#[derive(sqlx::FromRow)]
struct Claimed {
    id: i64,
    token: Vec<u8>,
}

pub(super) async fn resolve(
    pool: &PgPool,
    api: &Api,
    oauth: &OAuth,
    admins: &Admins,
    session: String,
) -> WebResult<Option<Account>> {
    let mut stored = load(pool, &session).await?;
    if stored.as_ref().is_some_and(|row| row.refresh_due) {
        refresh_role(pool, api, oauth, &session).await?;
        stored = load(pool, &session).await?;
    }
    Ok(stored.map(|stored| Account {
        role: admins.apply(stored.id, stored.role),
        id: stored.id,
        login: stored.login,
        csrf: stored.csrf,
        session,
    }))
}

async fn load(pool: &PgPool, session: &str) -> WebResult<Option<Stored>> {
    Ok(sqlx::query_as(
        r#"
SELECT
    account.id,
    account.login,
    CASE
        WHEN account.role_checked_at + $2 > now()
            THEN account.role
        ELSE 'contributor'::mappings_web.role
    END AS role,
    session.csrf,
    account.role_refresh_at <= now() AS refresh_due
FROM mappings_web.session
INNER JOIN mappings_web.account ON session.account = account.id
WHERE session.hash = $1 AND session.expires_at > now()
"#,
    )
    .bind(session)
    .bind(ROLE_LIFETIME)
    .fetch_optional(pool)
    .await?)
}

async fn refresh_role(pool: &PgPool, api: &Api, oauth: &OAuth, session: &str) -> WebResult<()> {
    let claimed: Option<Claimed> = sqlx::query_as(
        r#"
UPDATE mappings_web.account
SET role_refresh_at = now() + $2
FROM mappings_web.session
WHERE
    session.hash = $1
    AND session.expires_at > now()
    AND account.id = session.account
    AND account.role_refresh_at <= now()
RETURNING account.id, session.token
"#,
    )
    .bind(session)
    .bind(ROLE_RETRY)
    .fetch_optional(pool)
    .await?;
    let Some(claimed) = claimed else {
        return Ok(());
    };
    let Some(token) = oauth.seal.open(session, &claimed.token) else {
        return end(pool, session).await;
    };
    match api.role(&token).await {
        Ok(role) => {
            sqlx::query(
                r#"
UPDATE mappings_web.account
SET role = $2, role_checked_at = now(), role_refresh_at = now() + $3
FROM mappings_web.session
WHERE
    session.hash = $1
    AND session.expires_at > now()
    AND account.id = session.account
"#,
            )
            .bind(session)
            .bind(role)
            .bind(ROLE_LIFETIME)
            .execute(pool)
            .await?;
        }
        Err(ApiError::Unauthorized) => return end(pool, session).await,
        Err(error) => eprintln!(
            "Role refresh for GitHub account {} failed: {error}",
            claimed.id
        ),
    }
    Ok(())
}

pub(super) async fn start(
    pool: &PgPool,
    seal: &Seal,
    replaced: Option<&str>,
    identity: &Identity,
    role: Role,
    access_token: &str,
) -> WebResult<String> {
    let secret = token()?;
    let session = hash(&secret);
    let mut transaction = pool.begin().await?;
    sqlx::query(
        r#"
INSERT INTO mappings_web.account (
    id, login, role, role_checked_at, role_refresh_at, signed_in_at
) VALUES ($1, $2, $3, now(), now() + $4, now())
ON CONFLICT (id) DO UPDATE SET
    login = excluded.login,
    role = excluded.role,
    role_checked_at = excluded.role_checked_at,
    role_refresh_at = excluded.role_refresh_at,
    signed_in_at = excluded.signed_in_at
"#,
    )
    .bind(identity.id)
    .bind(&identity.login)
    .bind(role)
    .bind(ROLE_LIFETIME)
    .execute(&mut *transaction)
    .await?;
    sqlx::query("DELETE FROM mappings_web.session WHERE expires_at <= now() OR hash = $1")
        .bind(replaced)
        .execute(&mut *transaction)
        .await?;
    sqlx::query(
        r#"
INSERT INTO mappings_web.session (hash, account, csrf, token, expires_at)
VALUES ($1, $2, $3, $4, now() + $5)
"#,
    )
    .bind(&session)
    .bind(identity.id)
    .bind(token()?)
    .bind(seal.seal(&session, access_token)?)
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
