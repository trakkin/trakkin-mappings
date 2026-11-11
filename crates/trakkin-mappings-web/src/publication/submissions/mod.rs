mod create;

pub(super) use create::submit;

use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};

use super::{Upstream, github};
use crate::{
    github::{Publisher, Pull, PullStatus},
    response::{WebError, WebResult},
    state::{App, Indexed},
};

#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub(super) struct Contribution {
    pub(super) id: i64,
    status: PullStatus,
    edits: i32,
    #[schema(required = true)]
    pull_number: Option<i64>,
    repository: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
#[schema(as = ContributionAction)]
pub(super) enum Action {
    Refresh,
    Retry,
}

#[derive(sqlx::FromRow)]
struct Current {
    id: i64,
    account: i64,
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
    async fn lock(conn: &mut PgConnection, id: i64) -> WebResult<Self> {
        sqlx::query_as(
            "SELECT
                 id, account, repository, instance, base_branch,
                 branch, pull_number, commit_id, login,
                 jsonb_array_length(edits) AS edits
             FROM mappings_web.contribution WHERE id = $1 FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(pull_changed)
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

    fn matches(&self, pull: &Pull) -> bool {
        pull.local
            && pull.branch == self.branch
            && pull.base == self.base_branch
            && pull.head == self.commit_id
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

    async fn sync(
        &self,
        conn: &mut PgConnection,
        publisher: &Publisher<'_>,
        number: i64,
    ) -> WebResult<()> {
        let pull = publisher.pull(number).await?;
        let matches = self.matches(&pull);
        if self.pull_number.is_none() && !matches {
            return Err(pull_changed());
        }
        let status = if matches || pull.status.closed() {
            pull.status
        } else {
            PullStatus::Changed
        };
        sqlx::query(
            "UPDATE mappings_web.contribution SET pull_number = $2, status = $3 WHERE id = $1",
        )
        .bind(self.id)
        .bind(number)
        .bind(status)
        .execute(conn)
        .await?;
        Ok(())
    }
}

fn draft_changed() -> WebError {
    WebError::conflict("The draft changed. Review the new patch.")
}

fn pull_changed() -> WebError {
    WebError::conflict("The pull request changed. Refresh its status and review it on GitHub.")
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
        "SELECT id, status, jsonb_array_length(edits) AS edits, pull_number, repository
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

pub(super) async fn manage(app: &App, account: i64, id: i64, action: Action) -> WebResult<()> {
    let github = github(app)?;
    let indexed = app.require_indexed().await?;
    github.upstream.target(&indexed)?;
    let mut tx = app.pool.begin().await?;
    let current = Current::lock(&mut tx, id).await?;
    if current.account != account {
        return Err(pull_changed());
    }
    current.check(&github.upstream, &indexed)?;
    let publisher = github.publisher().await?;
    let number = match (action, current.pull_number) {
        (Action::Retry, None) => current.deliver(&publisher).await?,
        (_, number) => number.ok_or_else(pull_changed)?,
    };
    current.sync(&mut tx, &publisher, number).await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn reconcile(
    app: &App,
    number: i64,
    branch: Option<&str>,
    author: Option<i64>,
) -> WebResult<()> {
    let github = github(app)?;
    let id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM mappings_web.contribution
         WHERE
             repository = $1
             AND (pull_number = $2 OR (pull_number IS NULL AND branch = $3))",
    )
    .bind(github.api.repository.as_str())
    .bind(number)
    .bind(branch)
    .fetch_optional(&app.pool)
    .await?;
    let Some(id) = id else {
        return Ok(());
    };
    let indexed = app.require_indexed().await?;
    github.upstream.target(&indexed)?;
    let mut tx = app.pool.begin().await?;
    let current = Current::lock(&mut tx, id).await?;
    current.check(&github.upstream, &indexed)?;
    let publisher = github.publisher().await?;
    let expected = match current.pull_number {
        Some(known) => known == number,
        None => author == Some(publisher.bot_id()),
    };
    if expected {
        current.sync(&mut tx, &publisher, number).await?;
        tx.commit().await?;
    }
    Ok(())
}
