use std::{
    fs,
    sync::{Arc, Mutex, MutexGuard},
};

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::types::Json;
use trakkin_mappings_corpus::{Commit, Location, testing::git};
use trakkin_mappings_index::Index;
use trakkin_mappings_language::{Digest, EVALUATION_REVISION};
use trakkin_mappings_source::testing::Database;
use trakkin_web::PublicUrl;

use super::{Upstream, build_preview, submissions, testing};
use crate::{
    auth, author,
    github::{GitHub, Installation, Repository},
    state::{App, Indexed},
    testing::{corpus::checkout, github::Fixture},
};

const TEXT: &str = "# Authored title\n#[source \"https://example.invalid/source\"]\nlibrary://episode/1 @5 <=> example.left://item/42 :: episode(episode=1..5)\n";
const COMMIT: &str = "dddddddddddddddddddddddddddddddddddddddd";
const REPOSITORY: &str = "trakkin/trakkin-mappings-video";
const UPSTREAM: &str = "https://github.com/trakkin/trakkin-mappings-video.git";

struct TestApp {
    app: Arc<App>,
    fixture: Arc<Mutex<Fixture>>,
    revision: Commit,
    base: String,
}

impl TestApp {
    fn github(&self) -> MutexGuard<'_, Fixture> {
        self.fixture.lock().unwrap()
    }

    async fn cookie(&self) -> String {
        let session = auth::token().unwrap();
        sqlx::query("UPDATE mappings_web.account SET role_refresh_at = now() + interval '1 hour'")
            .execute(&self.app.pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO mappings_web.session (hash, account, csrf, token, expires_at)
             VALUES ($1, 1, 'token', 'unused', now() + interval '1 hour')",
        )
        .bind(Digest::of_bytes(session.as_bytes()).to_string())
        .execute(&self.app.pool)
        .await
        .unwrap();
        format!("trakkin_session={session}")
    }

    async fn entry(&self, account: i64) -> Value {
        let entries = submissions::by_author(&self.app.pool, account, None, 2)
            .await
            .unwrap();
        assert_eq!(entries.len(), 1);
        serde_json::to_value(&entries[0]).unwrap()
    }
}

fn with_app(test: impl AsyncFnOnce(TestApp)) {
    let database = Database::start();
    let directory = tempfile::tempdir().unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let url = database.url.as_str();
            let (checkout, revision) = checkout(directory.path());
            let location = Location::new(UPSTREAM, "main").unwrap();
            let upstream =
                testing::local(Repository::parse(REPOSITORY).unwrap(), location, checkout);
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
    agreement_title,
    agreement_url,
    evaluator
)
VALUES (
    'test', $1, $2, 'main', 'Agreement', 'https://example.invalid/CLA.md', $3
)
"#,
            )
            .bind(revision.as_str())
            .bind(UPSTREAM)
            .bind(EVALUATION_REVISION)
            .execute(&pool)
            .await
            .unwrap();
            let (api, fixture) = Fixture::start(upstream.repository.clone()).await.unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}/preview/review", listener.local_addr().unwrap());
            let public_url = PublicUrl::parse(&base).unwrap();
            let github = GitHub {
                api,
                installation: Installation::testing(),
                oauth: auth::OAuth::testing("http://127.0.0.1:9", &public_url),
                upstream,
                admins: auth::Admins::Repository,
            };
            let app = Arc::new(App::new(pool, url.into(), public_url, Some(github)));
            let router = crate::server::router(app.clone());
            let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
            test(TestApp {
                app,
                fixture,
                revision,
                base,
            })
            .await;
            server.abort();
        });
}

async fn save_draft(app: &App, edits: &[author::DraftItem]) -> i64 {
    sqlx::query_scalar(
        "UPDATE mappings_web.draft SET edits = $1, version = version + 1
         WHERE account = 1 RETURNING version",
    )
    .bind(Json(edits))
    .fetch_one(&app.pool)
    .await
    .unwrap()
}

#[test]
fn retrying_an_interrupted_submission_preserves_the_patch_and_attribution() {
    with_app(async |test| {
        let initial = testing::stage(&test.app, 1, TEXT).await.unwrap();
        let agreement = initial.agreement.as_ref().map(|a| a.url.as_str());
        let submit = async |version, preview: &Digest, accepted: Option<&str>| {
            submissions::submit(&test.app, 1, "reader-1", version, preview, accepted).await
        };
        assert_eq!(
            submit(1, &Digest::of_bytes(b"stale"), agreement)
                .await
                .unwrap_err()
                .status(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            submit(1, &initial.digest, None).await.unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );
        assert!(test.github().commits.is_empty());
        test.github().interrupt = Some("/git/commits");
        assert!(submit(1, &initial.digest, agreement).await.is_err());
        assert_eq!(author::draft(&test.app, 1).await.unwrap().1.len(), 1);
        test.github().interrupt = Some("/pulls");
        assert_eq!(
            submit(1, &initial.digest, agreement).await.unwrap(),
            StatusCode::ACCEPTED
        );
        assert!(author::draft(&test.app, 1).await.unwrap().1.is_empty());
        assert_eq!(
            submit(1, &initial.digest, agreement).await.unwrap(),
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            submit(1, &initial.digest, agreement).await.unwrap(),
            StatusCode::NO_CONTENT
        );
        let mock = test.github();
        assert_eq!(mock.pulls.len(), 1);
        assert_eq!(mock.refs.len(), 1);
        let branch = mock.refs.keys().next().unwrap();
        assert!(branch.starts_with("contributions/"));
        let commit = mock.commits.last().unwrap();
        assert_eq!(
            commit["author"],
            json!({"name": "reader-1", "email": "1+reader-1@users.noreply.github.com"})
        );
        assert_eq!(
            commit["committer"],
            json!({"name": "mappings[bot]", "email": "300+mappings[bot]@users.noreply.github.com"})
        );
        assert_eq!(commit["parents"], json!([test.revision.as_str()]));
        assert_eq!(mock.trees[0]["base_tree"], initial.tree);
        assert_eq!(
            mock.trees[0]["tree"][0]["content"],
            initial.files[0].after.as_ref().unwrap().as_str()
        );
    });
}

#[test]
fn paged_drafts_preview_and_submit_all_one_hundred_changes() {
    with_app(async |test| {
        let app = &test.app;
        testing::stage(app, 1, TEXT).await.unwrap();
        let cookie = test.cookie().await;
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("cookie", cookie.parse().unwrap());
        let user = auth::required(app, &headers).await.unwrap();
        let mut edits = (1..=101)
            .map(|i| {
                testing::item(&format!(
                    "library://episode/{i} <=> example.left://item/{i}"
                ))
                .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            author::save(app, &user, 1, edits.clone())
                .await
                .unwrap_err()
                .status(),
            StatusCode::BAD_REQUEST
        );
        edits.pop();
        author::save(app, &user, 1, edits.clone()).await.unwrap();
        let client = reqwest::Client::new();
        let get = async |query: &str| {
            client
                .get(format!("{}/api/changes?{query}", test.base))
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
        let preview = build_preview(app, &edits).await.unwrap();
        let patch = get("page=11&limit=9&preview=true").await;
        assert_eq!(patch["back"], last["back"]);
        assert_eq!(patch["drafts"], json!([]));
        assert_eq!(patch["preview"]["token"], preview.digest.to_string());
        let selected = get(&format!("limit=9&change={}", edits[99].key)).await;
        assert_eq!(selected["selected"], 0);
        assert_eq!(selected["drafts"], last["drafts"]);
        let agreement = preview.agreement.as_ref().map(|a| a.url.as_str());
        submissions::submit(app, 1, "reader-1", 2, &preview.digest, agreement)
            .await
            .unwrap();
        assert_eq!(test.entry(1).await["edits"], 100);
    });
}

#[test]
fn concurrent_retries_count_once_and_the_hourly_limit_preserves_the_draft() {
    with_app(async |test| {
        let app = &test.app;
        let draft = testing::stage(app, 1, TEXT).await.unwrap();
        let agreement = draft.agreement.as_ref().map(|a| a.url.as_str());
        let (mut version, edits) = author::draft(app, 1).await.unwrap();
        let submit =
            |version| submissions::submit(app, 1, "reader-1", version, &draft.digest, agreement);
        for _ in 0..10 {
            let (first, second) = tokio::join!(submit(version), submit(version));
            assert_eq!(first.unwrap(), StatusCode::NO_CONTENT);
            assert_eq!(second.unwrap(), StatusCode::NO_CONTENT);
            version = save_draft(app, &edits).await;
        }
        assert_eq!(
            submit(version).await.unwrap_err().status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(author::draft(app, 1).await.unwrap().1.len(), 1);
        assert_eq!(
            submissions::by_author(&app.pool, 1, None, 100)
                .await
                .unwrap()
                .len(),
            10
        );
        let page = submissions::by_author(&app.pool, 1, Some(3), 3)
            .await
            .unwrap();
        assert_eq!(page.len(), 2);
        assert_eq!(page[1].id, 1);
        let mock = test.github();
        assert_eq!(mock.commits.len(), 10);
        assert_eq!(mock.pulls.len(), 10);
    });
}

#[tokio::test]
async fn preview_requires_the_indexed_revision() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (mut corpus, revision) = checkout(path);
    let agreement = corpus.refresh().unwrap().manifest().agreement.clone();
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
                agreement: agreement.clone(),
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
        agreement: None,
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
