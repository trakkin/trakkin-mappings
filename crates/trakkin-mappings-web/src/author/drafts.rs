use serde::{Deserialize, Serialize};
use sqlx::types::Json;
use trakkin_mappings_corpus::{Edit, Patch};
use trakkin_mappings_language::Digest;

use crate::{
    auth,
    response::{WebError, WebResult},
    state::App,
};

pub(crate) const DRAFT_LIMIT: usize = 100;

#[derive(Clone, Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct DraftItem {
    #[schema(value_type = String)]
    pub key: Digest,
    #[schema(value_type = Option<String>)]
    pub original: Option<Digest>,
    #[schema(value_type = Option<String>)]
    pub expected: Option<Digest>,
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<String>,
    #[schema(value_type = Option<String>)]
    pub proposal: Option<Digest>,
}

impl DraftItem {
    pub fn append_to(&self, patch: &mut Patch) {
        match (&self.original, &self.expected, &self.text) {
            (Some(id), Some(expected), Some(text)) if id == &self.key => {
                patch.edits.push(Edit::Replace {
                    id: id.clone(),
                    expected: expected.clone(),
                    text: text.clone(),
                });
            }
            (original, expected, text) => {
                if let (Some(id), Some(expected)) = (original, expected) {
                    patch.edits.push(Edit::Remove {
                        id: id.clone(),
                        expected: expected.clone(),
                    });
                }
                if let Some(text) = text {
                    patch.edits.push(Edit::Add { text: text.clone() });
                }
            }
        }
    }

    pub(super) fn identity(&self) -> &Digest {
        self.original.as_ref().unwrap_or(&self.key)
    }
}

pub(crate) async fn draft(app: &App, account: i64) -> WebResult<(i64, Vec<DraftItem>)> {
    let row: Option<(i64, Json<Vec<DraftItem>>)> =
        sqlx::query_as("SELECT version, edits FROM mappings_web.draft WHERE account = $1")
            .bind(account)
            .fetch_optional(&app.pool)
            .await?;
    Ok(row
        .map(|(version, edits)| (version, edits.0))
        .unwrap_or_default())
}

pub(crate) async fn draft_size(app: &App, account: i64) -> WebResult<i32> {
    let size: Option<i32> = sqlx::query_scalar(
        "SELECT jsonb_array_length(edits) FROM mappings_web.draft WHERE account = $1",
    )
    .bind(account)
    .fetch_optional(&app.pool)
    .await?;
    Ok(size.unwrap_or_default())
}

pub(crate) async fn save(
    app: &App,
    user: &auth::Account,
    version: i64,
    edits: Vec<DraftItem>,
) -> WebResult<()> {
    if edits.len() > DRAFT_LIMIT || serde_json::to_vec(&edits)?.len() > 8 * 1024 * 1024 {
        return Err(WebError::bad(
            "Your draft is full. Submit or discard changes before adding more.",
        ));
    }
    let mut tx = app.pool.begin().await?;
    sqlx::query("INSERT INTO mappings_web.draft (account) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    let saved = sqlx::query(
        "UPDATE mappings_web.draft
         SET version = version + 1, edits = $3
         WHERE account = $1 AND version = $2",
    )
    .bind(user.id)
    .bind(version)
    .bind(Json(edits))
    .execute(&mut *tx)
    .await?;
    if saved.rows_affected() == 0 {
        return Err(changed());
    }
    tx.commit().await?;
    Ok(())
}

/// Empties the draft and stops updating a pull request with it.
pub(crate) async fn discard(app: &App, user: &auth::Account, version: i64) -> WebResult<()> {
    let discarded = sqlx::query(
        "UPDATE mappings_web.draft
         SET version = version + 1, contribution = NULL, edits = '[]'
         WHERE account = $1 AND version = $2",
    )
    .bind(user.id)
    .bind(version)
    .execute(&app.pool)
    .await?;
    if discarded.rows_affected() == 0 {
        return Err(changed());
    }
    Ok(())
}

fn changed() -> WebError {
    WebError::conflict("Your draft changed. Reload it and try again.")
}
