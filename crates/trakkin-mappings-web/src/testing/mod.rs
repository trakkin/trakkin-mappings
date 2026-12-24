#[cfg(test)]
pub(crate) mod corpus;
pub(crate) mod github;

use std::{net::SocketAddr, sync::Arc};

use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    response::Redirect,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use trakkin_mappings_changelog::History;
use trakkin_mappings_corpus::{Corpus, Location};
use trakkin_web::with_query;

use crate::{
    auth::{Admins, CALLBACK_PATH, OAuth},
    github::{GitHub, Installation, Repository},
    publication::testing::{local, submit},
    server,
    state::App,
};

const REPOSITORY: &str = "example/trakkin-demo";

#[derive(Deserialize)]
struct Login {
    redirect_uri: String,
    state: String,
}

pub fn location() -> Result<Location> {
    Ok(Location::new(
        &format!("https://github.com/{REPOSITORY}.git"),
        "main",
    )?)
}

async fn authorize(
    State(callback): State<String>,
    Query(login): Query<Login>,
) -> Result<Redirect, StatusCode> {
    if login.redirect_uri != callback {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(Redirect::to(&with_query(
        callback,
        &[("state", &login.state), ("code", "fixture")],
    )))
}

async fn access_token(
    State(callback): State<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    if body["redirect_uri"] != callback {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(Json(json!({"access_token":"local-fixture","scope":""})))
}

pub async fn router(
    pool: PgPool,
    database_url: String,
    corpus: Corpus,
    address: SocketAddr,
    drafts: &[String],
) -> Result<Router> {
    ensure!(
        address.ip().is_loopback() && !corpus.location().is_remote(),
        "Fixture services require a local checkout and loopback listener"
    );
    sqlx::migrate!().run(&pool).await?;
    let origin = format!("http://{address}");
    let public_url = server::public_url(Some(&origin))?;
    let repository = Repository::parse(REPOSITORY)?;
    let (api, _) = github::Fixture::start(&pool, repository.clone()).await?;
    let callback = public_url.absolute(CALLBACK_PATH).expect("demo public URL");
    let oauth = Router::new()
        .route(&public_url.path(OAuth::AUTHORIZE_PATH), get(authorize))
        .route(&public_url.path(OAuth::TOKEN_PATH), post(access_token))
        .with_state(callback);
    let history = History::open(&corpus.location())?;
    let github = GitHub {
        api,
        installation: Installation::testing(),
        oauth: OAuth::testing(&origin, &public_url),
        upstream: local(repository, location()?, corpus),
        admins: Admins::Repository,
    };
    eprintln!(
        "Local sign-in: {}",
        public_url.absolute("/login").expect("demo public URL")
    );
    let mut app = App::new(pool, database_url, public_url, Some(github));
    app.history = Some(history);
    app.maintenance = Some(crate::Maintenance {
        corpus: true,
        discovery: true,
        auto_publish: false,
    });
    let app = Arc::new(app);
    for (i, text) in drafts.iter().enumerate() {
        submit(&app, 100 + i as i64, text).await?;
    }
    Ok(server::router(app).merge(oauth))
}
