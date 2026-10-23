use std::time::Duration;

use sqlx::PgPool;

use super::{
    Account, Admins, Role, hash,
    oauth::{Grant, OAuth, Renewal},
    seal::{Purpose, Seal},
    token,
};
use crate::{
    github::{Api, ApiError, Identity},
    response::WebResult,
};

pub(super) const COOKIE: &str = "trakkin_session";
pub(super) const LIFETIME: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const ROLE_LIFETIME: Duration = Duration::from_secs(60 * 60);
const ROLE_RETRY: Duration = Duration::from_secs(5 * 60);
const RENEWAL_MARGIN: Duration = Duration::from_secs(5 * 60);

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
    refresh_token: Option<Vec<u8>>,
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
RETURNING
    account.id,
    session.token,
    CASE
        WHEN session.token_expires_at <= now() + $3
            THEN session.refresh_token
    END AS refresh_token
"#,
    )
    .bind(session)
    .bind(ROLE_RETRY)
    .bind(RENEWAL_MARGIN)
    .fetch_optional(pool)
    .await?;
    let Some(claimed) = claimed else {
        return Ok(());
    };
    let token = if let Some(sealed) = &claimed.refresh_token {
        let Some(refresh) = oauth.seal.open(Purpose::Refresh, session, sealed) else {
            return end(pool, session).await;
        };
        match oauth.renew(&refresh).await {
            Renewal::Renewed(grant) => {
                if !store_renewal(pool, &oauth.seal, session, sealed, &grant).await? {
                    return Ok(());
                }
                grant.access_token
            }
            Renewal::Rejected => return end(pool, session).await,
            Renewal::Unavailable => {
                eprintln!(
                    "Sign-in token renewal unavailable for GitHub account {}",
                    claimed.id
                );
                return Ok(());
            }
        }
    } else {
        let Some(token) = oauth.seal.open(Purpose::SignIn, session, &claimed.token) else {
            return end(pool, session).await;
        };
        token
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

fn renewal(
    seal: &Seal,
    session: &str,
    grant: &Grant,
) -> WebResult<(Option<Vec<u8>>, Option<Duration>)> {
    Ok(match (&grant.refresh_token, grant.expires_in) {
        (Some(refresh), Some(seconds)) => (
            Some(seal.seal(Purpose::Refresh, session, refresh)?),
            Some(Duration::from_secs(seconds.into())),
        ),
        _ => (None, None),
    })
}

async fn store_renewal(
    pool: &PgPool,
    seal: &Seal,
    session: &str,
    previous: &[u8],
    grant: &Grant,
) -> WebResult<bool> {
    let (refresh, expires_in) = renewal(seal, session, grant)?;
    let updated = sqlx::query(
        r#"
UPDATE mappings_web.session
SET token = $2, refresh_token = $3, token_expires_at = now() + $4
WHERE hash = $1 AND expires_at > now() AND refresh_token = $5
"#,
    )
    .bind(session)
    .bind(seal.seal(Purpose::SignIn, session, &grant.access_token)?)
    .bind(refresh)
    .bind(expires_in)
    .bind(previous)
    .execute(pool)
    .await?;
    Ok(updated.rows_affected() == 1)
}

pub(super) async fn start(
    pool: &PgPool,
    seal: &Seal,
    replaced: Option<&str>,
    identity: &Identity,
    role: Role,
    grant: &Grant,
) -> WebResult<String> {
    let secret = token()?;
    let session = hash(&secret);
    let (refresh, expires_in) = renewal(seal, &session, grant)?;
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
INSERT INTO mappings_web.session (
    hash, account, csrf, token, refresh_token, token_expires_at, expires_at
) VALUES ($1, $2, $3, $4, $5, now() + $6, now() + $7)
"#,
    )
    .bind(&session)
    .bind(identity.id)
    .bind(token()?)
    .bind(seal.seal(Purpose::SignIn, &session, &grant.access_token)?)
    .bind(refresh)
    .bind(expires_in)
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
