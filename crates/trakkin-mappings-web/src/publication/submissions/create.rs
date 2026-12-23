use std::collections::BTreeMap;

use axum::http::StatusCode;
use sqlx::{PgConnection, Postgres, Transaction, types::Json};
use trakkin_mappings_language::{Digest, parse_record};
use trakkin_mappings_maintenance::{Job, Origin, Queue};

use super::{Action, Current, Editing, draft_changed, editing, manage, summary};
use crate::{
    auth,
    author::{self, DraftItem},
    github::Publisher,
    publication::{Preview, build_preview, github},
    response::{WebError, WebResult},
    state::App,
};

struct Draft {
    tx: Transaction<'static, Postgres>,
    preview: Preview,
    edits: Vec<DraftItem>,
    originals: BTreeMap<Digest, String>,
    editing: Option<Editing>,
}

async fn take_draft(
    app: &App,
    account: i64,
    version: i64,
    digest: &Digest,
    agreement: Option<&str>,
) -> WebResult<Option<Draft>> {
    let (current, edits) = author::draft(app, account).await?;
    if current != version {
        return Ok(None);
    }
    let editing = editing(&app.pool, account, version).await?;
    let preview = build_preview(app, &edits, editing.as_ref()).await?;
    if &preview.digest != digest {
        return Err(WebError::conflict(
            "The patch changed. Review the new preview.",
        ));
    }
    if agreement != preview.agreement.as_ref().map(|a| a.url.as_str()) {
        return Err(WebError::bad("Accept the current contribution agreement."));
    }
    let originals = originals(app, &edits).await?;
    let mut tx = app.pool.begin().await?;
    let changed = sqlx::query(
        "UPDATE mappings_web.draft SET
             version = version + 1, edits = '[]', contribution = NULL
         WHERE account = $1 AND version = $2",
    )
    .bind(account)
    .bind(version)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() != 1 {
        tx.rollback().await?;
        return Ok(None);
    }
    Ok(Some(Draft {
        tx,
        preview,
        edits,
        originals,
        editing,
    }))
}

pub(crate) async fn publish(
    app: &App,
    user: &auth::Account,
    version: i64,
    digest: &Digest,
    agreement: Option<&str>,
) -> WebResult<StatusCode> {
    let _coordinator = app.index.try_coordinate().await?.ok_or_else(|| {
        WebError::conflict(
            "Another job or publication is updating the mappings. Try again when it finishes.",
        )
    })?;
    let Draft {
        mut tx,
        preview,
        edits,
        editing,
        ..
    } = take_draft(app, user.id, version, digest, agreement)
        .await?
        .ok_or_else(draft_changed)?;
    if editing.is_some() {
        return Err(WebError::conflict(
            "Finish editing the existing pull request first.",
        ));
    }
    let message = format!(
        "data(mappings): update {}\n\nTrakkin-Preview: {digest}",
        summary(edits.len() as i32, &user.login)
    );
    let publisher = github(app)?.publisher().await?;
    let commit = publisher
        .commit(
            &preview.tree,
            &preview.files,
            preview.revision.as_str(),
            user.id,
            &user.login,
            &message,
        )
        .await?;
    Queue::insert(&mut tx, Job::Corpus, None, Origin::Admin, None).await?;
    publisher.advance(&preview.base_branch, &commit).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn submit(
    app: &App,
    account: i64,
    login: &str,
    version: i64,
    digest: &Digest,
    agreement: Option<&str>,
) -> WebResult<StatusCode> {
    let github = github(app)?;
    let Some(Draft {
        mut tx,
        preview,
        edits,
        originals,
        editing,
    }) = take_draft(app, account, version, digest, agreement).await?
    else {
        return resume(app, account, version, digest).await;
    };
    check_limit(&mut tx, account).await?;
    let publisher = github.publisher().await?;
    let (id, parent) = if let Some(editing) = editing {
        let parent = revise(&mut tx, &publisher, editing.id, &edits).await?;
        (editing.id, parent)
    } else {
        let id = sqlx::query_scalar(
            "INSERT INTO mappings_web.contribution (
                 account, repository, instance, base_branch, revision, branch
             ) VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
        )
        .bind(account)
        .bind(github.api.repository.as_str())
        .bind(preview.instance)
        .bind(preview.base_branch)
        .bind(preview.revision.as_str())
        .bind(format!("contributions/{}", &auth::token()?[..24]))
        .fetch_one(&mut *tx)
        .await?;
        (id, preview.revision.to_string())
    };
    let message = format!(
        "data(mappings): update {}\n\nTrakkin-Contribution: {id}",
        summary(edits.len() as i32, login)
    );
    let commit = publisher
        .commit(
            &preview.tree,
            &preview.files,
            &parent,
            account,
            login,
            &message,
        )
        .await?;
    sqlx::query(
        "INSERT INTO mappings_web.submission (
             account,
             version,
             contribution,
             login,
             preview,
             agreement,
             edits,
             originals,
             parent,
             commit_id
         ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(account)
    .bind(version)
    .bind(id)
    .bind(login)
    .bind(digest.to_string())
    .bind(agreement)
    .bind(Json(edits))
    .bind(Json(originals))
    .bind(parent)
    .bind(commit)
    .execute(&mut *tx)
    .await?;
    // Persist the exact commit before changing a ref. A retry can then recognize an interrupted push.
    tx.commit().await?;
    match manage(app, account, id, version, Action::Retry).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(error) => {
            eprintln!(
                "GitHub delivery pending for contribution {id}: {}",
                error.into_message()
            );
            Ok(StatusCode::ACCEPTED)
        }
    }
}

async fn resume(app: &App, account: i64, version: i64, digest: &Digest) -> WebResult<StatusCode> {
    let previous: Option<(i64, bool)> = sqlx::query_as(
        "SELECT contribution, delivered FROM mappings_web.submission
         WHERE account = $1 AND version = $2 AND preview = $3",
    )
    .bind(account)
    .bind(version)
    .bind(digest.to_string())
    .fetch_optional(&app.pool)
    .await?;
    let (id, delivered) = previous.ok_or_else(draft_changed)?;
    if !delivered {
        manage(app, account, id, version, Action::Retry).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn originals(app: &App, edits: &[DraftItem]) -> WebResult<BTreeMap<Digest, String>> {
    let ids = edits
        .iter()
        .filter_map(|e| e.original.clone())
        .collect::<Vec<_>>();
    let originals = app.index.record_sources(&ids).await?;
    for edit in edits {
        if let Some(id) = &edit.original {
            let original = originals
                .get(id)
                .ok_or_else(|| WebError::conflict("Original mapping is no longer indexed."))?;
            let record = parse_record(original, Default::default())?;
            if Some(record.revision()) != edit.expected.as_ref() || record.assertion_id() != *id {
                return Err(WebError::conflict(
                    "Original mapping changed. Review the current version.",
                ));
            }
        }
    }

    Ok(originals)
}

async fn check_limit(conn: &mut PgConnection, account: i64) -> WebResult<()> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mappings_web.submission
         WHERE account = $1 AND submitted_at > now() - interval '1 hour'",
    )
    .bind(account)
    .fetch_one(conn)
    .await?;
    if count >= 10 {
        return Err(WebError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "You can submit ten changes per hour. Try again later.",
        ));
    }
    Ok(())
}

async fn revise(
    conn: &mut PgConnection,
    publisher: &Publisher<'_>,
    id: i64,
    edits: &[DraftItem],
) -> WebResult<String> {
    let current = Current::lock(conn, id).await?;
    current.editable(publisher).await?;
    let unchanged: bool = sqlx::query_scalar(
        "SELECT edits = $3 FROM mappings_web.submission
         WHERE account = $1 AND version = $2",
    )
    .bind(current.account)
    .bind(current.version)
    .bind(Json(edits))
    .fetch_one(conn)
    .await?;
    if unchanged {
        return Err(WebError::bad(
            "Edit the draft before updating the pull request.",
        ));
    }
    Ok(current.commit_id)
}
