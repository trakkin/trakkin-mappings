mod create;

pub(super) use create::submit;

use axum::http::StatusCode;
use serde::Serialize;
use sqlx::{PgConnection, PgPool};

use super::{Upstream, github};
use crate::{
    github::Publisher,
    response::{WebError, WebResult},
    state::{App, Indexed},
};

#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub(super) struct Contribution {
    pub(super) id: i64,
    edits: i32,
    #[schema(required = true)]
    pull_number: Option<i64>,
    repository: String,
}

#[derive(sqlx::FromRow)]
struct Current {
    repository: String,
    instance: String,
    base_branch: String,
    branch: String,
    pull_number: Option<i64>,
    commit_id: String,
    login: String,
    edits: i32,
}

impl Current {
    async fn lock(conn: &mut PgConnection, account: i64, id: i64) -> WebResult<Self> {
        sqlx::query_as(
            "SELECT
                 repository, instance, base_branch, branch,
                 pull_number, commit_id, login,
                 jsonb_array_length(edits) AS edits
             FROM mappings_web.contribution WHERE id = $1 AND account = $2 FOR UPDATE",
        )
        .bind(id)
        .bind(account)
        .fetch_optional(conn)
        .await?
        .ok_or_else(|| WebError::new(StatusCode::NOT_FOUND, "Submission not found."))
    }

    fn check(&self, upstream: &Upstream, indexed: &Indexed) -> WebResult<()> {
        if self.instance != indexed.instance
            || self.base_branch != indexed.location.branch()
            || self.repository != upstream.repository.as_str()
        {
            return Err(WebError::conflict(
                "This submission belongs to another repository, branch or corpus.",
            ));
        }
        Ok(())
    }

    async fn deliver(&self, publisher: &Publisher<'_>) -> WebResult<i64> {
        publisher
            .open_pull(
                &self.branch,
                &self.base_branch,
                &self.commit_id,
                &format!("Update {}", summary(self.edits, &self.login)),
                &self.login,
            )
            .await
    }
}

fn draft_changed() -> WebError {
    WebError::conflict("The draft changed. Review the new patch.")
}

fn summary(count: i32, login: &str) -> String {
    let noun = if count == 1 { "mapping" } else { "mappings" };
    format!("{count} {noun} by @{login}")
}

pub(super) async fn by_author(
    pool: &PgPool,
    account: i64,
    after: Option<i64>,
    limit: u32,
) -> WebResult<Vec<Contribution>> {
    Ok(sqlx::query_as(
        "SELECT id, jsonb_array_length(edits) AS edits, pull_number, repository
         FROM mappings_web.contribution
         WHERE account = $1 AND id < $2
         ORDER BY id DESC LIMIT $3",
    )
    .bind(account)
    .bind(after.unwrap_or(i64::MAX))
    .bind(i64::from(limit))
    .fetch_all(pool)
    .await?)
}

pub(super) async fn retry(app: &App, account: i64, id: i64) -> WebResult<()> {
    let github = github(app)?;
    let indexed = app.require_indexed().await?;
    github.upstream.target(&indexed)?;
    let mut tx = app.pool.begin().await?;
    let current = Current::lock(&mut tx, account, id).await?;
    if current.pull_number.is_some() {
        return Ok(());
    }
    current.check(&github.upstream, &indexed)?;
    let number = current.deliver(&github.publisher().await?).await?;
    sqlx::query("UPDATE mappings_web.contribution SET pull_number = $2 WHERE id = $1")
        .bind(id)
        .bind(number)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
