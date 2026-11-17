pub(crate) mod jobs;

use axum::{
    Json,
    extract::{Query, State},
    http::HeaderMap,
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::{
    auth::{self, Admins, Permission, Role},
    response::{WebError, WebResult},
    state::WebState,
};

const ACCOUNTS_PER_PAGE: usize = 20;

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct AccountsQuery {
    #[serde(default)]
    #[param(required = false)]
    page: u32,
    #[serde(default)]
    #[param(required = false)]
    q: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Admin {
    repository: String,
    #[schema(required = true)]
    corpus: Option<String>,
    publishing: bool,
    maintenance: bool,
    accounts: Vec<Listed>,
    has_more: bool,
}

#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
struct Stored {
    id: i64,
    login: String,
    role: Role,
    role_checked: String,
    signed_in: String,
    sessions: i64,
}

#[derive(Serialize, utoipa::ToSchema)]
struct Listed {
    role: Role,
    account: Stored,
}

#[utoipa::path(
    get, path = "/api/admin",
    operation_id = "getAdmin",
    summary = "List recent accounts and their effective repository roles",
    params(AccountsQuery),
    responses(
        (status = 200, description = "List recent accounts and their effective repository roles", body = Admin),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn admin(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<AccountsQuery>,
) -> WebResult<Json<Admin>> {
    auth::authorized(&app, &headers, Permission::Administer).await?;
    let github = app
        .github
        .as_ref()
        .ok_or_else(|| WebError::unavailable("GitHub is not configured."))?;
    let location = app.index.status().await?.map(|status| status.location);
    let (accounts, has_more) = accounts(&app.pool, &github.admins, query.page, &query.q).await?;
    Ok(Json(Admin {
        repository: github.api.repository.to_string(),
        maintenance: app.maintenance.is_some(),
        publishing: location
            .as_ref()
            .is_some_and(|location| github.api.repository.matches_location(location)),
        corpus: location.as_ref().map(ToString::to_string),
        accounts,
        has_more,
    }))
}

async fn accounts(
    pool: &PgPool,
    admins: &Admins,
    page: u32,
    search: &str,
) -> WebResult<(Vec<Listed>, bool)> {
    let mut stored: Vec<Stored> = sqlx::query_as(
        r#"
SELECT
    account.id,
    account.login,
    account.role,
    to_char(
        account.role_checked_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI'
    ) AS role_checked,
    to_char(
        account.signed_in_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI'
    ) AS signed_in,
    (
        SELECT count(*) FROM mappings_web.session
        WHERE session.account = account.id AND session.expires_at > now()
    ) AS sessions
FROM mappings_web.account
WHERE
    $1 = ''
    OR strpos(lower(account.login), lower($1)) > 0
    OR account.id::text = $1
ORDER BY account.signed_in_at DESC, account.id DESC
LIMIT $2 OFFSET $3
"#,
    )
    .bind(search.trim())
    .bind(ACCOUNTS_PER_PAGE as i64 + 1)
    .bind(i64::from(page) * ACCOUNTS_PER_PAGE as i64)
    .fetch_all(pool)
    .await?;
    let has_more = stored.len() > ACCOUNTS_PER_PAGE;
    stored.truncate(ACCOUNTS_PER_PAGE);
    let accounts = stored
        .into_iter()
        .map(|account| Listed {
            role: admins.apply(account.id, account.role),
            account,
        })
        .collect();
    Ok((accounts, has_more))
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;
    use trakkin_mappings_source::testing::Database;

    use super::{Admin, accounts};
    use crate::auth::{Admins, Role};

    #[test]
    fn lists_accounts_with_their_effective_roles() {
        let database = Database::start();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(list(database.url.as_str()));
    }

    async fn list(database_url: &str) {
        let pool = PgPool::connect(database_url).await.unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        sqlx::query(
            r#"
INSERT INTO mappings_web.account (
    id, login, role, role_checked_at, role_refresh_at, signed_in_at
) VALUES
(1, 'owner', 'admin', now(), now(), now() - interval '1 day'),
(2, 'listed', 'contributor', now(), now(), now())
"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"
INSERT INTO mappings_web.session (hash, account, csrf, token, expires_at)
VALUES
('live', 2, 'csrf', '\x00', now() + interval '1 day'),
('expired', 2, 'csrf', '\x00', now() - interval '1 day')
"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        let admins = Admins::parse("2").unwrap();
        let (listed, has_more) = accounts(&pool, &admins, 0, "").await.unwrap();
        assert!(!has_more);
        let summary: Vec<_> = listed
            .iter()
            .map(|listed| {
                (
                    listed.account.login.as_str(),
                    listed.role,
                    listed.account.role,
                    listed.account.sessions,
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("listed", Role::Admin, Role::Contributor, 1),
                ("owner", Role::Maintainer, Role::Admin, 0),
            ]
        );
        let page = serde_json::to_value(Admin {
            repository: "upstream/mappings".into(),
            corpus: Some("https://example.invalid/mirror.git (branch main)".into()),
            publishing: false,
            maintenance: true,
            accounts: listed,
            has_more,
        })
        .unwrap();
        assert_eq!(page["repository"], "upstream/mappings");
        assert_eq!(page["publishing"], false);
        assert_eq!(page["accounts"][0]["role"], "Admin");
        assert_eq!(page["accounts"][1]["account"]["login"], "owner");

        sqlx::query(
            "INSERT INTO mappings_web.account (
                 id, login, role, role_checked_at, role_refresh_at, signed_in_at
             )
             SELECT
                 id,
                 'user' || id AS login,
                 'contributor' AS role,
                 now() AS role_checked_at,
                 now() AS role_refresh_at,
                 now() AS signed_in_at
             FROM generate_series(3, 22) AS id",
        )
        .execute(&pool)
        .await
        .unwrap();
        let (first, more) = accounts(&pool, &admins, 0, "").await.unwrap();
        assert!(more);
        assert_eq!(first.len(), 20);
        assert_eq!(first[19].account.id, 3);
        let (last, more) = accounts(&pool, &admins, 1, "").await.unwrap();
        assert!(!more);
        assert_eq!(last.len(), 2);
        assert_eq!(last[0].account.id, 2);

        let (matched, more) = accounts(&pool, &admins, 0, " IST ").await.unwrap();
        assert!(!more);
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].account.login, "listed");
        let (by_id, _) = accounts(&pool, &admins, 0, "1").await.unwrap();
        assert_eq!(by_id.last().unwrap().account.login, "owner");
        let (filtered, more) = accounts(&pool, &admins, 0, "user").await.unwrap();
        assert_eq!(filtered.len(), 20);
        assert!(!more);
        let (none, more) = accounts(&pool, &admins, 0, "%").await.unwrap();
        assert!(none.is_empty());
        assert!(!more);
    }
}
