use std::{fs, sync::Arc};

use axum::http::{HeaderMap, StatusCode};
use serde_json::{Value, json};
use trakkin_mappings_corpus::{Location, testing::git};
use trakkin_mappings_index::Index;
use trakkin_mappings_language::{Digest, EVALUATION_REVISION};
use trakkin_mappings_source::testing::Database;
use trakkin_web::PublicUrl;

use super::{Upstream, testing};
use crate::{
    auth, author,
    github::{Api, GitHub, Repository},
    state::{App, Indexed},
    testing::corpus::checkout,
};

const TEXT: &str = "# Authored title\n#[source \"https://example.invalid/source\"]\nlibrary://episode/1 @5 <=> example.left://item/42 :: episode(episode=1..5)\n";
const COMMIT: &str = "dddddddddddddddddddddddddddddddddddddddd";
const REPOSITORY: &str = "trakkin/trakkin-mappings-video";
const UPSTREAM: &str = "https://github.com/trakkin/trakkin-mappings-video.git";

#[test]
fn drafts_page_and_preview_all_one_hundred_changes() {
    let database = Database::start();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(page_and_preview(database.url.as_str()));
}

async fn page_and_preview(url: &str) {
    let directory = tempfile::tempdir().unwrap();
    let (checkout, revision) = checkout(directory.path());
    let repository = Repository::parse(REPOSITORY).unwrap();
    let location = Location::new(UPSTREAM, "main").unwrap();
    let upstream = testing::local(repository.clone(), location, checkout);
    let pool = sqlx::PgPool::connect(url).await.unwrap();
    Index::install(&pool).await.unwrap();
    sqlx::migrate!().run(&pool).await.unwrap();
    sqlx::query(
        r#"
INSERT INTO corpus.state (
    instance,
    visible,
    repository,
    branch,
    evaluator
)
VALUES (
    'test', $1, $2, 'main', $3
)
"#,
    )
    .bind(revision.as_str())
    .bind(UPSTREAM)
    .bind(EVALUATION_REVISION)
    .execute(&pool)
    .await
    .unwrap();
    let session = auth::token().unwrap();
    sqlx::query(
        "INSERT INTO mappings_web.account VALUES (
             1, 'reader-1', 'contributor', now(), now() + interval '1 hour', now()
         )",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO mappings_web.session (hash, account, csrf, token, expires_at)
         VALUES ($1, 1, 'token', 'unused', now() + interval '1 hour')",
    )
    .bind(Digest::of_bytes(session.as_bytes()).to_string())
    .execute(&pool)
    .await
    .unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/preview/review", listener.local_addr().unwrap());
    let public_url = PublicUrl::parse(&base).unwrap();
    let github = GitHub {
        api: Api::new("http://127.0.0.1:9", repository).unwrap(),
        oauth: auth::OAuth::testing("http://127.0.0.1:9", &public_url),
        upstream,
        admins: auth::Admins::Repository,
    };
    let app = Arc::new(App::new(pool, url.into(), public_url, Some(github)));
    let router = crate::server::router(app.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let cookie = format!("trakkin_session={session}");
    let mut headers = HeaderMap::new();
    headers.insert("cookie", cookie.parse().unwrap());
    let user = auth::required(&app, &headers).await.unwrap();
    let mut edits = (1..=101)
        .map(|i| {
            testing::item(&format!(
                "library://episode/{i} <=> example.left://item/{i}"
            ))
            .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        author::save(&app, &user, 0, edits.clone())
            .await
            .unwrap_err()
            .status(),
        StatusCode::BAD_REQUEST
    );
    edits.pop();
    author::save(&app, &user, 0, edits.clone()).await.unwrap();
    let client = reqwest::Client::new();
    let get = async |query: &str| {
        client
            .get(format!("{base}/api/changes?{query}"))
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };
    let first = get("limit=9").await;
    assert_eq!(first["draft_count"], 100);
    assert_eq!(first["drafts"].as_array().unwrap().len(), 9);
    let last = get("page=11&limit=9").await;
    assert_eq!(last["drafts"].as_array().unwrap().len(), 1);
    assert_eq!(last["drafts"][0]["key"], edits[99].key.to_string());
    let patch = get("page=11&limit=9&preview=true").await;
    assert_eq!(patch["back"], last["back"]);
    assert_eq!(patch["drafts"], json!([]));
    assert_eq!(patch["preview"]["revision"], revision.as_str());
    assert_eq!(patch["preview"]["diff"]["stats"]["deletions"], 0);
    let selected = get(&format!("limit=9&change={}", edits[99].key)).await;
    assert_eq!(selected["selected"], 0);
    assert_eq!(selected["drafts"], last["drafts"]);
    server.abort();
}

#[tokio::test]
async fn preview_requires_the_indexed_revision() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (corpus, revision) = checkout(path);
    let location = Location::new(UPSTREAM, "main").unwrap();
    let upstream = testing::local(
        Repository::parse(REPOSITORY).unwrap(),
        location.clone(),
        corpus,
    );
    let edits = [testing::item(TEXT).unwrap()];
    let preview = || {
        upstream.preview(
            &edits,
            Indexed {
                revision: revision.clone(),
                instance: "test".into(),
                location: location.clone(),
            },
        )
    };
    let before = preview().await.unwrap();
    assert_eq!(before.revision, revision);
    let file = path.join(&before.files[0].path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, "example.left://item/2 <=> library://episode/2\n").unwrap();
    git(path, &["add", "mappings"]);
    git(path, &["commit", "-m", "update mappings"]);
    assert!(matches!(preview().await, Err(error) if error.status() == StatusCode::CONFLICT));
}

#[test]
fn contribution_requires_the_index_to_follow_the_configured_repository() {
    let directory = tempfile::tempdir().unwrap();
    let upstream = Upstream {
        cache: directory.path().into(),
        repository: Repository::parse(REPOSITORY).unwrap(),
        corpus: Arc::default(),
    };
    let indexed = |url: &str| Indexed {
        revision: COMMIT.parse().unwrap(),
        instance: "test".into(),
        location: Location::new(url, "main").unwrap(),
    };
    let followed = upstream.target(&indexed(UPSTREAM)).unwrap();
    assert_eq!(followed.branch(), "main");
    let error = upstream
        .target(&indexed(
            "https://github.com/trakkin/trakkin-mappings-print.git",
        ))
        .unwrap_err();
    assert_eq!(error.status(), StatusCode::SERVICE_UNAVAILABLE);
}
