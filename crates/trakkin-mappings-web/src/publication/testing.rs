use std::sync::{Arc, Mutex};

use anyhow::{Result, ensure};
use axum::http::StatusCode;
use sqlx::types::Json;
use trakkin_mappings_corpus::{Corpus, Location};
use trakkin_mappings_language::parse_record;

use super::{Checkout, Preview, Upstream, build_preview, submissions};
use crate::{author::DraftItem, github::Repository, response::WebError, state::App};

fn failure(error: WebError) -> anyhow::Error {
    anyhow::anyhow!("{}", error.into_message())
}

pub(crate) async fn submit(app: &App, account: i64, text: &str) -> Result<()> {
    let preview = stage(app, account, text).await?;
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
        corpus: Arc::new(Mutex::new(Some(Checkout { location, corpus }))),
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

pub(super) async fn stage(app: &App, account: i64, text: &str) -> Result<Preview> {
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
    sqlx::query("INSERT INTO mappings_web.draft (account, version, edits) VALUES ($1, 1, $2)")
        .bind(account)
        .bind(Json(&edits))
        .execute(&app.pool)
        .await?;
    build_preview(app, &edits, None).await.map_err(failure)
}
