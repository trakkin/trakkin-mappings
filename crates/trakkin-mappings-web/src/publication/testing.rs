use std::sync::{Arc, Mutex};

use anyhow::{Result, ensure};
use axum::http::StatusCode;
use sqlx::types::Json;
use trakkin_mappings_corpus::{Corpus, Location};
use trakkin_mappings_language::parse_record;

use super::{Checkout, Preview, Upstream, build_preview, submissions};
use crate::{
    author::{self, DraftItem},
    github::Repository,
    response::WebError,
    state::App,
};

fn failure(error: WebError) -> anyhow::Error {
    anyhow::anyhow!("{}", error.into_message())
}

pub(crate) async fn submit(app: &App, account: i64, text: &str) -> Result<()> {
    if !submissions::list(&app.pool, account, None, None, 1)
        .await
        .map_err(failure)?
        .is_empty()
    {
        return Ok(());
    }
    let preview = prepare(app, account, text).await?;
    let status = submissions::submit(
        app,
        account,
        &format!("reader-{account}"),
        1,
        &preview.digest,
        preview.agreement.as_ref().map(|a| a.url.as_str()),
    )
    .await
    .map_err(failure)?;
    ensure!(
        status == StatusCode::NO_CONTENT,
        "Failed to open fixture pull request"
    );
    Ok(())
}

pub(crate) fn local(repository: Repository, location: Location, corpus: Corpus) -> Upstream {
    Upstream {
        cache: corpus.location().repository().into(),
        repository,
        corpus: Arc::new(Mutex::new(Some(Checkout {
            location,
            corpus,
            indexed: None,
        }))),
    }
}

pub(super) fn item(text: &str) -> Result<DraftItem> {
    Ok(DraftItem {
        key: parse_record(text, Default::default())?.assertion_id(),
        original: None,
        expected: None,
        text: Some(text.into()),
        findings: vec![],
        proposal: None,
    })
}

pub(super) async fn prepare(app: &App, account: i64, text: &str) -> Result<Preview> {
    let edits = vec![item(text)?];
    sqlx::query(
        "INSERT INTO mappings_web.account VALUES (
             $1, $2, 'contributor', now(), now(), now()
         ) ON CONFLICT DO NOTHING",
    )
    .bind(account)
    .bind(format!("reader-{account}"))
    .execute(&app.pool)
    .await?;
    let saved = sqlx::query(
        "INSERT INTO mappings_web.draft (account, version, edits)
         VALUES ($1, 1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(account)
    .bind(Json(&edits))
    .execute(&app.pool)
    .await?;
    if saved.rows_affected() == 0 {
        let (version, items) = author::draft(app, account).await.map_err(failure)?;
        ensure!(
            version == 1 && serde_json::to_value(items)? == serde_json::to_value(&edits)?,
            "Account {account} already has a different draft"
        );
    }
    build_preview(app, &edits, None).await.map_err(failure)
}
