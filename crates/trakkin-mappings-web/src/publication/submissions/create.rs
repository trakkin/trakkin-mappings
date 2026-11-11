use axum::http::StatusCode;
use sqlx::{PgConnection, Postgres, Transaction, types::Json};
use trakkin_mappings_language::{Digest, parse_record};

use super::{Action, draft_changed, manage, summary};
use crate::{
    auth,
    author::{self, DraftItem},
    publication::{Preview, build_preview, github},
    response::{WebError, WebResult},
    state::App,
};

struct Draft {
    tx: Transaction<'static, Postgres>,
    preview: Preview,
    edits: Vec<DraftItem>,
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
    let preview = build_preview(app, &edits).await?;
    if &preview.digest != digest {
        return Err(WebError::conflict(
            "The patch changed. Review the new preview.",
        ));
    }
    if agreement != preview.agreement.as_ref().map(|a| a.url.as_str()) {
        return Err(WebError::bad("Accept the current contribution agreement."));
    }
    check_originals(app, &edits).await?;
    let mut tx = app.pool.begin().await?;
    let changed = sqlx::query(
        "UPDATE mappings_web.draft SET
             version = version + 1, edits = '[]'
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
    Ok(Some(Draft { tx, preview, edits }))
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
    }) = take_draft(app, account, version, digest, agreement).await?
    else {
        return resume(app, account, version, digest).await;
    };
    check_limit(&mut tx, account).await?;
    let publisher = github.publisher().await?;
    let id: i64 = sqlx::query_scalar(
        "SELECT nextval(pg_get_serial_sequence('mappings_web.contribution', 'id')) AS id",
    )
    .fetch_one(&mut *tx)
    .await?;
    let message = format!(
        "data(mappings): update {}\n\nTrakkin-Contribution: {id}",
        summary(edits.len() as i32, login)
    );
    let commit = publisher
        .commit(
            &preview.tree,
            &preview.files,
            preview.revision.as_str(),
            account,
            login,
            &message,
        )
        .await?;
    sqlx::query(
        "INSERT INTO mappings_web.contribution (
             id,
             account,
             version,
             login,
             preview,
             agreement,
             edits,
             repository,
             instance,
             base_branch,
             branch,
             commit_id
         ) OVERRIDING SYSTEM VALUE
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
    )
    .bind(id)
    .bind(account)
    .bind(version)
    .bind(login)
    .bind(digest.to_string())
    .bind(agreement)
    .bind(Json(edits))
    .bind(github.api.repository.as_str())
    .bind(preview.instance)
    .bind(preview.base_branch)
    .bind(format!("contributions/{}", &auth::token()?[..24]))
    .bind(commit)
    .execute(&mut *tx)
    .await?;
    // Persist the exact commit before changing a ref. A retry can then recognize an interrupted push.
    tx.commit().await?;
    match manage(app, account, id, Action::Retry).await {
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
    let previous: Option<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT id, pull_number FROM mappings_web.contribution
         WHERE account = $1 AND version = $2 AND preview = $3",
    )
    .bind(account)
    .bind(version)
    .bind(digest.to_string())
    .fetch_optional(&app.pool)
    .await?;
    let (id, pull) = previous.ok_or_else(draft_changed)?;
    if pull.is_none() {
        manage(app, account, id, Action::Retry).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn check_originals(app: &App, edits: &[DraftItem]) -> WebResult<()> {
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
    Ok(())
}

async fn check_limit(conn: &mut PgConnection, account: i64) -> WebResult<()> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mappings_web.contribution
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
