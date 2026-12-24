mod create;
pub(crate) mod http;

pub(super) use create::{publish, submit};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool, QueryBuilder};
use trakkin_mappings_corpus::Commit;

use super::{Upstream, github};
use crate::{
    github::{Publisher, Pull, PullStatus},
    response::{WebError, WebResult},
    state::{App, Indexed},
};

/// A pull request and the changes that were last submitted to it.
#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub(super) struct Submission {
    pub(super) id: i64,
    version: i64,
    login: String,
    status: PullStatus,
    changes: i32,
    delivered: bool,
    #[schema(required = true)]
    pull_number: Option<i64>,
    repository: String,
    #[schema(value_type = String, format = DateTime)]
    submitted_at: DateTime<Utc>,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
#[schema(as = SubmissionAction)]
pub(super) enum Action {
    Edit,
    Withdraw,
    Refresh,
    Retry,
}

#[derive(sqlx::FromRow)]
pub(super) struct Editing {
    id: i64,
    pub(super) pull_number: i64,
    revision: String,
    #[sqlx(flatten)]
    target: Target,
}

#[derive(sqlx::FromRow)]
struct Target {
    repository: String,
    instance: String,
    base_branch: String,
}

#[derive(sqlx::FromRow)]
struct Current {
    id: i64,
    account: i64,
    version: i64,
    #[sqlx(flatten)]
    target: Target,
    branch: String,
    pull_number: Option<i64>,
    parent: String,
    commit_id: String,
    login: String,
    edits: i32,
    delivered: bool,
}

impl Editing {
    pub(super) fn original(&self, upstream: &Upstream, indexed: &Indexed) -> WebResult<Commit> {
        self.target.check(upstream, indexed)?;
        Ok(self.revision.parse()?)
    }
}

impl Target {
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
}

impl Current {
    async fn lock(conn: &mut PgConnection, id: i64) -> WebResult<Self> {
        sqlx::query("SELECT id FROM mappings_web.contribution WHERE id = $1 FOR UPDATE")
            .bind(id)
            .execute(&mut *conn)
            .await?;
        sqlx::query_as(
            "SELECT
                 id, account, version, repository, instance, base_branch,
                 branch, pull_number, parent, commit_id, login,
                 jsonb_array_length(edits) AS edits, delivered
             FROM mappings_web.current_submission WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(pull_changed)
    }

    fn matches(&self, pull: &Pull) -> bool {
        pull.local && pull.branch == self.branch && pull.base == self.target.base_branch
    }

    async fn editable(&self, publisher: &Publisher<'_>) -> WebResult<i64> {
        let number = self.pull_number.ok_or_else(pull_changed)?;
        let pull = publisher.pull(number).await?;
        if !self.delivered
            || !self.matches(&pull)
            || pull.head != self.commit_id
            || pull.status.closed()
        {
            return Err(pull_changed());
        }
        Ok(number)
    }

    async fn deliver(&self, publisher: &Publisher<'_>) -> WebResult<i64> {
        if let Some(number) = self.pull_number {
            let pull = publisher.pull(number).await?;
            if !self.matches(&pull) {
                return Err(pull_changed());
            }
            if pull.head != self.commit_id {
                if pull.head != self.parent || pull.status.closed() {
                    return Err(pull_changed());
                }
                publisher.advance(&self.branch, &self.commit_id).await?;
            }
            Ok(number)
        } else {
            publisher
                .open_pull(
                    &self.branch,
                    &self.target.base_branch,
                    &self.commit_id,
                    &format!("Update {}", summary(self.edits, &self.login)),
                    &self.login,
                )
                .await
        }
    }

    async fn sync(
        &self,
        conn: &mut PgConnection,
        publisher: &Publisher<'_>,
        number: i64,
    ) -> WebResult<()> {
        let pull = publisher.pull(number).await?;
        let matches = self.matches(&pull);
        let delivered = matches && pull.head == self.commit_id;
        if self.pull_number.is_none() && !delivered {
            return Err(pull_changed());
        }
        let awaiting_push = !self.delivered && matches && pull.head == self.parent;
        let status = if delivered || awaiting_push || pull.status.closed() {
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
        .execute(&mut *conn)
        .await?;
        if delivered && !self.delivered {
            sqlx::query(
                "UPDATE mappings_web.submission SET delivered = TRUE
                 WHERE account = $1 AND version = $2",
            )
            .bind(self.account)
            .bind(self.version)
            .execute(conn)
            .await?;
        }
        Ok(())
    }

    async fn edit(&self, conn: &mut PgConnection, publisher: &Publisher<'_>) -> WebResult<()> {
        self.editable(publisher).await?;
        let changed = sqlx::query(
            "UPDATE mappings_web.draft d
             SET version = d.version + 1, contribution = s.contribution, edits = s.edits
             FROM mappings_web.submission s
             WHERE
                 d.account = $1 AND d.edits = '[]' AND d.contribution IS NULL
                 AND s.account = $1 AND s.version = $2",
        )
        .bind(self.account)
        .bind(self.version)
        .execute(conn)
        .await?;
        if changed.rows_affected() != 1 {
            return Err(WebError::conflict(
                "Submit or discard your current draft before editing a pull request.",
            ));
        }
        Ok(())
    }
}

fn draft_changed() -> WebError {
    WebError::conflict("Your draft changed. Review the new patch.")
}

fn pull_changed() -> WebError {
    WebError::conflict("The pull request changed. Refresh its status and review it on GitHub.")
}

fn summary(count: i32, login: &str) -> String {
    let noun = if count == 1 { "mapping" } else { "mappings" };
    format!("{count} {noun} by @{login}")
}

/// Lists the submissions of an account, or what it can review in an indexed repository.
pub(super) async fn list(
    pool: &PgPool,
    account: i64,
    review: Option<&Indexed>,
    cursor: Option<i64>,
    limit: usize,
) -> WebResult<Vec<Submission>> {
    let mut sql = QueryBuilder::new(
        "SELECT
             id, version, login, status, jsonb_array_length(edits) AS changes,
             delivered, pull_number, repository, submitted_at
         FROM mappings_web.current_submission WHERE id < ",
    );
    sql.push_bind(cursor.unwrap_or(i64::MAX));
    if let Some(indexed) = review {
        sql.push(" AND delivered AND status IN ('open', 'changes_requested', 'approved')")
            .push(" AND account <> ")
            .push_bind(account)
            .push(" AND instance = ")
            .push_bind(&indexed.instance)
            .push(" AND base_branch = ")
            .push_bind(indexed.location.branch());
    } else {
        sql.push(" AND account = ").push_bind(account);
    }
    sql.push(" ORDER BY id DESC LIMIT ").push_bind(limit as i64);
    Ok(sql.build_query_as().fetch_all(pool).await?)
}

pub(super) async fn editing(
    pool: &PgPool,
    account: i64,
    version: i64,
) -> WebResult<Option<Editing>> {
    Ok(sqlx::query_as(
        "SELECT c.id, c.pull_number, c.revision, c.repository, c.instance, c.base_branch
         FROM mappings_web.draft d
         INNER JOIN mappings_web.contribution c ON c.id = d.contribution
         WHERE d.account = $1 AND d.version = $2",
    )
    .bind(account)
    .bind(version)
    .fetch_optional(pool)
    .await?)
}

pub(super) async fn manage(
    app: &App,
    account: i64,
    id: i64,
    version: i64,
    action: Action,
) -> WebResult<()> {
    let github = github(app)?;
    let indexed = app.require_indexed().await?;
    github.upstream.target(&indexed)?;
    let mut tx = app.pool.begin().await?;
    let current = Current::lock(&mut tx, id).await?;
    if current.account != account || current.version != version {
        return Err(pull_changed());
    }
    current.target.check(&github.upstream, &indexed)?;
    let publisher = github.publisher().await?;
    if matches!(action, Action::Edit) {
        current.edit(&mut tx, &publisher).await?;
    } else {
        let number = if matches!(action, Action::Withdraw) {
            let number = current.editable(&publisher).await?;
            publisher.close(number).await?;
            number
        } else if matches!(action, Action::Retry) && !current.delivered {
            current.deliver(&publisher).await?
        } else {
            current.pull_number.ok_or_else(pull_changed)?
        };
        current.sync(&mut tx, &publisher, number).await?;
    }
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
    current.target.check(&github.upstream, &indexed)?;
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
