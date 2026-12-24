use std::{
    fs,
    sync::{Arc, Mutex, MutexGuard},
};

use aws_lc_rs::hmac;
use axum::http::{HeaderMap, StatusCode};
use serde_json::{Value, json};
use sqlx::types::Json;
use trakkin_mappings_corpus::{Commit, Location, testing::git};
use trakkin_mappings_index::Index;
use trakkin_mappings_language::{Digest, EVALUATION_REVISION};
use trakkin_mappings_maintenance::{Job, Queue};
use trakkin_mappings_source::testing::Database;
use trakkin_web::PublicUrl;

use super::{
    Upstream, build_preview,
    submissions::{self, Action},
    testing,
};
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

    async fn account(&self) -> auth::Account {
        let mut headers = HeaderMap::new();
        headers.insert("cookie", self.cookie().await.parse().unwrap());
        auth::required(&self.app, &headers).await.unwrap()
    }

    async fn open(&self, account: i64) -> i64 {
        testing::submit(&self.app, account, TEXT).await.unwrap();
        self.submission(account).await["id"].as_i64().unwrap()
    }

    async fn submission(&self, account: i64) -> Value {
        let found = submissions::list(&self.app.pool, account, None, None, 2)
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        serde_json::to_value(&found[0]).unwrap()
    }

    async fn review(&self, repo: &str, valid: bool) -> StatusCode {
        post_webhook(
            &self.base,
            "pull_request_review",
            repo,
            json!({"number": 1, "state": "closed"}),
            valid,
        )
        .await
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
            let (api, fixture) = Fixture::start(&pool, upstream.repository.clone())
                .await
                .unwrap();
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

async fn post_webhook(base: &str, event: &str, repo: &str, pull: Value, valid: bool) -> StatusCode {
    let payload = json!({
        "repository": {"full_name": repo},
        "installation": {"id": 123},
        "pull_request": pull,
    })
    .to_string();
    let key = hmac::Key::new(
        hmac::HMAC_SHA256,
        if valid {
            b"fixture-secret"
        } else {
            b"invalid-secret"
        },
    );
    let tag = hmac::sign(&key, payload.as_bytes());
    reqwest::Client::new()
        .post(format!("{base}/webhooks/github"))
        .header("x-github-event", event)
        .header(
            "x-hub-signature-256",
            format!("sha256={}", hex::encode(tag.as_ref())),
        )
        .body(payload)
        .send()
        .await
        .unwrap()
        .status()
}

#[test]
fn retrying_an_interrupted_submission_preserves_the_patch_and_attribution() {
    with_app(async |test| {
        let initial = testing::prepare(&test.app, 1, TEXT).await.unwrap();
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
fn signed_reviews_follow_github_and_block_changes_to_diverged_or_merged_pulls() {
    with_app(async |test| {
        let id = test.open(1).await;
        let manage = |action| submissions::manage(&test.app, 1, id, 1, action);
        let update = async || {
            assert_eq!(test.review(REPOSITORY, true).await, StatusCode::NO_CONTENT);
            test.submission(1).await["status"].clone()
        };

        test.github().pulls.get_mut(&1).unwrap().review = Some("CHANGES_REQUESTED");
        assert_eq!(
            test.review(REPOSITORY, false).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            test.review("wrong/repo", true).await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(test.submission(1).await["status"], "open");
        assert_eq!(update().await, "changes_requested");

        let head = {
            let mut mock = test.github();
            std::mem::replace(&mut mock.pulls.get_mut(&1).unwrap().head, COMMIT.into())
        };
        assert_eq!(update().await, "changed");
        assert!(manage(Action::Edit).await.is_err());
        assert!(manage(Action::Withdraw).await.is_err());

        test.github().pulls.get_mut(&1).unwrap().head = head;
        manage(Action::Refresh).await.unwrap();
        assert_eq!(test.submission(1).await["status"], "changes_requested");
        test.github().pulls.get_mut(&1).unwrap().review = Some("APPROVED");
        assert_eq!(update().await, "approved");
        test.github().pulls.get_mut(&1).unwrap().state = "MERGED";
        assert_eq!(update().await, "merged");
        assert_eq!(update().await, "merged");
        assert!(manage(Action::Withdraw).await.is_err());
        assert!(manage(Action::Edit).await.is_err());
    });
}

#[test]
fn revisions_advance_the_same_pull_request_once() {
    with_app(async |test| {
        let app = &test.app;
        let initial = testing::prepare(app, 1, TEXT).await.unwrap();
        let agreement = initial.agreement.as_ref().map(|a| a.url.as_str());
        let submit = async |version, digest: &Digest| {
            submissions::submit(app, 1, "reader-1", version, digest, agreement).await
        };
        assert_eq!(
            submit(1, &initial.digest).await.unwrap(),
            StatusCode::NO_CONTENT
        );
        let id = test.submission(1).await["id"].as_i64().unwrap();
        let original_head = test.github().pulls[&1].head.clone();

        let edit = async || {
            submissions::manage(app, 1, id, 1, Action::Edit)
                .await
                .unwrap();
            author::draft(app, 1).await.unwrap()
        };
        let (version, _) = edit().await;
        author::discard(app, &test.account().await, version)
            .await
            .unwrap();
        assert!(author::draft(app, 1).await.unwrap().1.is_empty());

        let (version, mut edits) = edit().await;
        assert_eq!(edits.len(), 1);
        assert!(submit(version, &initial.digest).await.is_err());
        edits[0].text = Some(TEXT.replace("Authored title", "Corrected title"));
        let version = save_draft(app, &edits).await;
        let editing = submissions::editing(&app.pool, 1, version)
            .await
            .unwrap()
            .unwrap();
        let revised = build_preview(app, &edits, Some(&editing)).await.unwrap();
        let (first, second) = tokio::join!(
            submit(version, &revised.digest),
            submit(version, &revised.digest),
        );
        assert_eq!(first.unwrap(), StatusCode::NO_CONTENT);
        assert_eq!(second.unwrap(), StatusCode::NO_CONTENT);
        assert_eq!(test.submission(1).await["status"], "open");

        let mock = test.github();
        let pull = &mock.pulls[&1];
        assert_eq!(mock.pulls.len(), 1);
        assert_eq!(mock.refs.len(), 1);
        assert_eq!(mock.commits.len(), 2);
        assert_ne!(pull.head, original_head);
        assert_eq!(mock.refs[&pull.branch], pull.head);
        assert_eq!(mock.commits[1]["parents"], json!([original_head]));
        assert_eq!(mock.trees[1]["base_tree"], initial.tree);
    });
}

#[test]
fn only_an_app_pull_can_recover_an_interrupted_submission() {
    with_app(async |test| {
        test.github().interrupt = Some("/pulls");
        let draft = testing::prepare(&test.app, 2, TEXT).await.unwrap();
        let agreement = draft.agreement.as_ref().map(|a| a.url.as_str());
        assert_eq!(
            submissions::submit(&test.app, 2, "reader-2", 1, &draft.digest, agreement)
                .await
                .unwrap(),
            StatusCode::ACCEPTED
        );
        let branch = test.github().pulls[&1].branch.clone();
        let opened = |author: i64| {
            post_webhook(
                &test.base,
                "pull_request",
                REPOSITORY,
                json!({"number": 1, "head": {"ref": branch}, "user": {"id": author}}),
                true,
            )
        };
        assert_eq!(opened(999).await, StatusCode::NO_CONTENT);
        assert_eq!(test.submission(2).await["status"], "opening");
        assert_eq!(opened(300).await, StatusCode::NO_CONTENT);
        assert_eq!(test.submission(2).await["status"], "open");
        assert_eq!(test.github().pulls.len(), 1);
    });
}

#[test]
fn reviews_require_a_maintainer_and_withdrawal_requires_the_author() {
    with_app(async |test| {
        let id = test.open(2).await;
        let base = &test.base;
        let client = reqwest::Client::new();
        assert!(
            submissions::manage(&test.app, 1, id, 1, Action::Withdraw)
                .await
                .is_err()
        );
        let get = async |path: String, cookie: &str| {
            let request = client.get(format!("{base}/api/{path}"));
            request.header("cookie", cookie).send().await.unwrap()
        };
        let inbox = "submissions?review=true";
        assert_eq!(
            get(inbox.into(), "").await.status(),
            StatusCode::UNAUTHORIZED
        );
        testing::prepare(&test.app, 1, TEXT).await.unwrap();
        let cookie = test.cookie().await;
        let changes = format!("submission?id={id}");
        assert_eq!(
            get(inbox.into(), &cookie).await.status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            get(changes.clone(), &cookie).await.status(),
            StatusCode::NOT_FOUND
        );
        sqlx::query("UPDATE mappings_web.account SET role = 'maintainer'")
            .execute(&test.app.pool)
            .await
            .unwrap();
        let review: Value = get(inbox.into(), &cookie).await.json().await.unwrap();
        assert_eq!(review["submissions"][0]["pull_number"], 1);
        assert_eq!(review["submissions"][0]["id"], id);
        let changes: Value = get(changes, &cookie).await.json().await.unwrap();
        assert_eq!(changes[0]["change"], "added");
        assert_eq!(
            changes[0]["comparison"]["left"][0]["entry"]["reference"],
            "library://episode/1"
        );
        let response = client
            .post(format!("{base}/api/submission"))
            .header("cookie", &cookie)
            .json(&json!({"id": id, "version": 1, "action": "withdraw", "csrf": "bad"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        submissions::manage(&test.app, 2, id, 1, Action::Withdraw)
            .await
            .unwrap();
        assert_eq!(test.github().pulls[&1].state, "CLOSED");
        let review: Value = get(inbox.into(), &cookie).await.json().await.unwrap();
        assert_eq!(review["submissions"], json!([]));
    });
}

#[test]
fn a_full_draft_is_listed_previewed_and_submitted() {
    with_app(async |test| {
        let app = &test.app;
        testing::prepare(app, 1, TEXT).await.unwrap();
        let cookie = test.cookie().await;
        let user = test.account().await;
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
        let get = async |path: &str| {
            client
                .get(format!("{}/api/draft{path}", test.base))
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
        let draft = get("").await;
        assert_eq!(draft["version"], 2);
        assert_eq!(draft["changes"].as_array().unwrap().len(), 100);
        let last = &draft["changes"][99];
        assert_eq!(last["key"], edits[99].key.to_string());
        assert_eq!(last["change"], "added");
        assert_eq!(
            last["pair"]["right"][0]["entry"]["reference"],
            "example.left://item/100"
        );
        let change = get(&format!("/change?key={}", edits[99].key)).await;
        assert_eq!(change["after"], json!(edits[99].text));
        let preview = build_preview(app, &edits, None).await.unwrap();
        let patch = get("/preview").await;
        assert_eq!(patch["changes"], 100);
        assert_eq!(patch["token"], preview.digest.to_string());
        let agreement = preview.agreement.as_ref().map(|a| a.url.as_str());
        submissions::submit(app, 1, "reader-1", 2, &preview.digest, agreement)
            .await
            .unwrap();
        assert_eq!(test.submission(1).await["changes"], 100);
    });
}

#[test]
fn concurrent_retries_count_once_and_the_hourly_limit_preserves_the_draft() {
    with_app(async |test| {
        let app = &test.app;
        let draft = testing::prepare(app, 1, TEXT).await.unwrap();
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
        let list = async |cursor, limit| {
            submissions::list(&app.pool, 1, None, cursor, limit)
                .await
                .unwrap()
        };
        let all = list(None, 100).await;
        assert_eq!(all.len(), 10);
        let page = list(Some(all[7].id), 3).await;
        assert_eq!(page.len(), 2);
        assert_eq!(page[1].id, all[9].id);
        let mock = test.github();
        assert_eq!(mock.commits.len(), 10);
        assert_eq!(mock.pulls.len(), 10);
    });
}

#[tokio::test]
async fn preview_can_follow_an_unrelated_commit_but_not_a_changed_neighbor() {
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
    let preview = |original| {
        upstream.preview(
            &edits,
            Indexed {
                revision: revision.clone(),
                instance: "test".into(),
                location: location.clone(),
                agreement: agreement.clone(),
            },
            original,
        )
    };
    let before = preview(None).await.unwrap();
    let commit = |text| {
        let file = path.join(&before.files[0].path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
        git(path, &["add", "mappings"]);
        git(path, &["commit", "-m", "update mappings"]);
    };
    commit("example.left://item/2 <=> library://episode/2\n");
    let after = preview(None).await.unwrap();
    assert_ne!(before.revision, after.revision);
    assert_ne!(before.files[0].before, after.files[0].before);
    assert_eq!(before.digest, after.digest);
    let revision = preview(Some(before.revision.clone())).await.unwrap();
    assert_eq!(revision.tree, before.tree);
    assert_eq!(revision.files[0].before, before.files[0].before);
    commit("example.left://item/42 <=> library://episode/2\n");
    for original in [None, Some(before.revision)] {
        assert!(
            matches!(preview(original).await, Err(error) if error.status() == StatusCode::CONFLICT)
        );
    }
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

#[test]
fn direct_publication_requires_an_admin_and_preserves_the_draft_on_failure() {
    with_app(async |test| {
        trakkin_mappings_maintenance::install(&test.app.pool)
            .await
            .unwrap();
        let queue = Queue::new(test.app.pool.clone());
        let draft = testing::prepare(&test.app, 1, TEXT).await.unwrap();
        let cookie = test.cookie().await;
        let client = reqwest::Client::new();
        let publish = async |csrf: &str| {
            client
                .post(format!("{}/api/draft/submit", test.base))
                .header("cookie", &cookie)
                .json(
                    &json!({"version":1,"csrf":csrf,"preview":draft.digest,"direct":true,
                    "accepted_agreement":draft.agreement.as_ref().unwrap().url}),
                )
                .send()
                .await
                .unwrap()
        };
        assert_eq!(publish("token").await.status(), StatusCode::FORBIDDEN);
        sqlx::query("UPDATE mappings_web.account SET role = 'admin'")
            .execute(&test.app.pool)
            .await
            .unwrap();
        assert_eq!(publish("bad").await.status(), StatusCode::FORBIDDEN);
        let held = test.app.index.coordinate().await.unwrap();
        let busy = publish("token").await;
        assert_eq!(busy.status(), StatusCode::CONFLICT);
        assert_eq!(
            busy.json::<Value>().await.unwrap()["message"],
            "Another job or publication is updating the mappings. Try again when it finishes."
        );
        assert_eq!(author::draft(&test.app, 1).await.unwrap().1.len(), 1);
        drop(held);
        test.github().reject_push = true;
        assert!(!publish("token").await.status().is_success());
        assert_eq!(author::draft(&test.app, 1).await.unwrap().1.len(), 1);
        assert!(queue.overview(0, None).await.unwrap().active.is_empty());
        test.github().reject_push = false;
        test.github().interrupt = Some("/git/refs/heads/main");
        assert_eq!(publish("token").await.status(), StatusCode::NO_CONTENT);
        assert!(author::draft(&test.app, 1).await.unwrap().1.is_empty());
        assert_eq!(publish("token").await.status(), StatusCode::CONFLICT);
        let jobs = queue.overview(0, None).await.unwrap().active;
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].job, Job::Corpus);
        let github = test.github();
        assert!(github.pulls.is_empty());
        assert!(github.refs.contains_key("main"));
        assert_eq!(
            github.commits.last().unwrap()["parents"][0],
            test.revision.as_str()
        );
    });
}
