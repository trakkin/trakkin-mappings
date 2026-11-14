use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Barrier;
use trakkin_mappings_source::testing::Database;
use trakkin_web::PublicUrl;

use super::{
    Admins, OAuth, Permission, Role, hash,
    oauth::Renewal,
    seal::{Purpose, Seal},
    session,
};
use crate::github::{Api, Identity, Repository};

const ACCOUNT: i64 = 7;
const TOKEN: &str = "sign-in-token";

struct Reply {
    path: &'static str,
    authorization: Option<String>,
    request: Option<Value>,
    status: StatusCode,
    body: Value,
    pause: Option<Arc<Barrier>>,
}

type Replies = Arc<Mutex<VecDeque<Reply>>>;

async fn github(State(replies): State<Replies>, request: Request) -> Response {
    let reply = replies
        .lock()
        .unwrap()
        .pop_front()
        .expect("unexpected GitHub request");
    assert_eq!(request.uri().path(), reply.path);
    if let Some(authorization) = &reply.authorization {
        assert_eq!(request.method(), Method::GET);
        assert_eq!(request.headers()["authorization"], authorization.as_str());
    }
    if let Some(expected) = reply.request {
        assert_eq!(request.method(), Method::POST);
        assert!(!request.headers().contains_key("authorization"));
        let body = axum::body::to_bytes(request.into_body(), 64 * 1024)
            .await
            .unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), expected);
    }
    if let Some(pause) = reply.pause {
        pause.wait().await;
        pause.wait().await;
    }
    (reply.status, Json(reply.body)).into_response()
}

async fn mock() -> (Api, OAuth, Replies) {
    let replies = Replies::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mock = Router::new().fallback(github).with_state(replies.clone());
    tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let api = Api::new(&base, Repository::parse("upstream/mappings").unwrap()).unwrap();
    let public_url = PublicUrl::parse(&base).unwrap();
    (api, OAuth::testing(&base, &public_url), replies)
}

fn role(token: &str, status: StatusCode, body: Value) -> Reply {
    Reply {
        path: "/repos/upstream/mappings",
        authorization: Some(format!("Bearer {token}")),
        request: None,
        status,
        body,
        pause: None,
    }
}

fn renewal(refresh_token: &str, status: StatusCode, body: Value) -> Reply {
    Reply {
        path: "/login/oauth/access_token",
        authorization: None,
        request: Some(json!({
            "client_id": "client-id",
            "client_secret": "client-secret",
            "grant_type": "refresh_token",
            "refresh_token": refresh_token,
        })),
        status,
        body,
        pause: None,
    }
}

async fn start(
    pool: &PgPool,
    oauth: &OAuth,
    replaced: Option<&str>,
    refresh_token: Option<&str>,
) -> String {
    let identity = Identity {
        id: ACCOUNT,
        login: "octocat".into(),
    };
    let grant = serde_json::from_value(json!({
        "access_token": TOKEN,
        "refresh_token": refresh_token,
        "expires_in": refresh_token.map(|_| 8 * 60 * 60),
    }))
    .unwrap();
    let secret = session::start(
        pool,
        &oauth.seal,
        replaced,
        &identity,
        Role::Maintainer,
        &grant,
    )
    .await
    .unwrap();
    hash(&secret)
}

#[tokio::test]
async fn renewal_only_treats_explicit_token_errors_as_revocation() {
    let (_, oauth, replies) = mock().await;
    for (status, error, rejected) in [
        (StatusCode::BAD_REQUEST, "bad_refresh_token", true),
        (StatusCode::BAD_REQUEST, "invalid_grant", true),
        (
            StatusCode::UNAUTHORIZED,
            "incorrect_client_credentials",
            false,
        ),
        (StatusCode::BAD_GATEWAY, "bad_refresh_token", false),
    ] {
        replies
            .lock()
            .unwrap()
            .push_back(renewal("refresh", status, json!({"error":error})));
        let result = oauth.renew("refresh").await;
        assert!(matches!(
            (result, rejected),
            (Renewal::Rejected, true) | (Renewal::Unavailable, false)
        ));
    }
    assert!(replies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn sign_in_rejects_tokens_with_repository_permissions() {
    let (_, oauth, replies) = mock().await;
    replies.lock().unwrap().push_back(renewal(
        "refresh",
        StatusCode::OK,
        json!({
            "access_token": TOKEN, "refresh_token": "next", "expires_in": 3600,
            "scope": "public_repo"
        }),
    ));
    assert!(matches!(oauth.renew("refresh").await, Renewal::Unavailable));
}

#[test]
fn repository_permissions_map_to_roles() {
    let role = |permissions: Value| Role::from_permissions(&permissions);
    assert_eq!(role(json!({"admin": true, "push": true})), Role::Admin);
    assert_eq!(role(json!({"maintain": true})), Role::Maintainer);
    assert_eq!(
        role(json!({"push": true, "triage": true})),
        Role::Maintainer
    );
    assert_eq!(
        role(json!({"triage": true, "pull": true})),
        Role::Contributor
    );
    assert_eq!(role(Value::Null), Role::Contributor);
}

#[test]
fn configured_admins_replace_repository_admins_only() {
    let repository = Admins::parse(" ").unwrap();
    assert!(matches!(repository, Admins::Repository));
    assert_eq!(repository.apply(3, Role::Admin), Role::Admin);

    let configured = Admins::parse("1, 2").unwrap();
    assert_eq!(configured.apply(1, Role::Contributor), Role::Admin);
    assert_eq!(configured.apply(3, Role::Admin), Role::Maintainer);
    assert_eq!(configured.apply(3, Role::Maintainer), Role::Maintainer);
    assert_eq!(configured.apply(3, Role::Contributor), Role::Contributor);

    assert!(Admins::parse("1,octocat").is_err());
    assert!(Admins::parse("0").is_err());
}

#[test]
fn maintainers_and_admins_review_contributions() {
    assert!(Role::Admin.grants(Permission::Review));
    assert!(Role::Maintainer.grants(Permission::Review));
    assert!(!Role::Contributor.grants(Permission::Review));
}

#[test]
fn only_admins_administer() {
    assert!(Role::Admin.grants(Permission::Administer));
    assert!(!Role::Maintainer.grants(Permission::Administer));
    assert!(!Role::Contributor.grants(Permission::Administer));
}

#[test]
fn sealed_tokens_are_bound_to_secret_purpose_and_session() {
    let seal = Seal::derive("client-secret");
    let sealed = seal.seal(Purpose::SignIn, "session", TOKEN).unwrap();
    assert!(
        !sealed
            .windows(TOKEN.len())
            .any(|bytes| bytes == TOKEN.as_bytes())
    );
    assert_eq!(
        seal.open(Purpose::SignIn, "session", &sealed).as_deref(),
        Some(TOKEN)
    );
    assert!(seal.open(Purpose::Refresh, "session", &sealed).is_none());
    assert!(seal.open(Purpose::SignIn, "other", &sealed).is_none());
    assert!(
        seal.open(Purpose::SignIn, "session", &sealed[..20])
            .is_none()
    );
    let rotated = Seal::derive("rotated-client-secret");
    assert!(rotated.open(Purpose::SignIn, "session", &sealed).is_none());
}

fn with_database(test: impl AsyncFnOnce(PgPool)) {
    let database = Database::start();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let pool = PgPool::connect(database.url.as_str()).await.unwrap();
            sqlx::migrate!().run(&pool).await.unwrap();
            test(pool).await;
        });
}

async fn expire_role(pool: &PgPool) {
    sqlx::query("UPDATE mappings_web.account SET role_refresh_at = now()")
        .execute(pool)
        .await
        .unwrap();
}

async fn sessions(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM mappings_web.session")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[test]
fn sessions_refresh_repository_roles_and_end_when_revoked() {
    with_database(refresh_roles);
}

async fn refresh_roles(pool: PgPool) {
    let (api, oauth, replies) = mock().await;
    let reply = |status, body| replies.lock().unwrap().push_back(role(TOKEN, status, body));
    let pending = || replies.lock().unwrap().len();
    let first = start(&pool, &oauth, None, None).await;
    let current = start(&pool, &oauth, Some(&first), None).await;
    assert_eq!(sessions(&pool).await, 1);

    let resolve = async |admins: &Admins| {
        session::resolve(&pool, &api, &oauth, admins, current.clone())
            .await
            .unwrap()
    };
    let repository = Admins::Repository;

    let fresh = resolve(&repository).await.unwrap();
    assert_eq!((fresh.id, fresh.role), (ACCOUNT, Role::Maintainer));
    assert!(!fresh.may(Permission::Administer));

    expire_role(&pool).await;
    reply(StatusCode::OK, json!({"permissions": {"admin": true}}));
    let promoted = resolve(&repository).await.unwrap();
    assert_eq!(promoted.role, Role::Admin);
    assert!(promoted.may(Permission::Administer));
    assert_eq!(pending(), 0);

    let configured = Admins::parse("99").unwrap();
    assert_eq!(
        resolve(&configured).await.unwrap().role,
        Role::Maintainer,
        "configured admins cap unlisted repository admins at maintainer"
    );

    expire_role(&pool).await;
    reply(StatusCode::BAD_GATEWAY, json!({}));
    assert_eq!(resolve(&repository).await.unwrap().role, Role::Admin);
    assert_eq!(pending(), 0);
    assert_eq!(
        resolve(&repository).await.unwrap().role,
        Role::Admin,
        "a failed refresh backs off instead of retrying on every request"
    );

    sqlx::query(
        r#"
UPDATE mappings_web.account SET
    role_checked_at = now() - interval '2 hours', role_refresh_at = now()
"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    reply(StatusCode::BAD_GATEWAY, json!({}));
    let stale = resolve(&repository).await.unwrap();
    assert_eq!(stale.role, Role::Contributor);
    assert!(!stale.may(Permission::Review));
    assert!(
        !resolve(&repository)
            .await
            .unwrap()
            .may(Permission::Administer)
    );
    assert_eq!(pending(), 0);

    expire_role(&pool).await;
    reply(StatusCode::NOT_FOUND, json!({}));
    assert_eq!(resolve(&repository).await.unwrap().role, Role::Contributor);

    expire_role(&pool).await;
    reply(StatusCode::UNAUTHORIZED, json!({}));
    assert!(resolve(&repository).await.is_none());
    assert_eq!(sessions(&pool).await, 0);
}

#[test]
fn sessions_renew_expiring_tokens_before_checking_roles() {
    with_database(renew_tokens);
}

async fn expire_token(pool: &PgPool) {
    sqlx::query("UPDATE mappings_web.session SET token_expires_at = now()")
        .execute(pool)
        .await
        .unwrap();
}

async fn stored_tokens(pool: &PgPool, seal: &Seal, session: &str) -> (String, Option<String>) {
    let (token, refresh): (Vec<u8>, Option<Vec<u8>>) =
        sqlx::query_as("SELECT token, refresh_token FROM mappings_web.session WHERE hash = $1")
            .bind(session)
            .fetch_one(pool)
            .await
            .unwrap();
    (
        seal.open(Purpose::SignIn, session, &token).unwrap(),
        refresh.map(|sealed| seal.open(Purpose::Refresh, session, &sealed).unwrap()),
    )
}

async fn renew_tokens(pool: PgPool) {
    let (api, oauth, replies) = mock().await;
    let reply = |next| replies.lock().unwrap().push_back(next);
    let pending = || replies.lock().unwrap().len();
    let current = start(&pool, &oauth, None, Some("refresh-1")).await;
    let resolve = async || {
        session::resolve(&pool, &api, &oauth, &Admins::Repository, current.clone())
            .await
            .unwrap()
    };
    let tokens = |token: &str, refresh: &str| (token.to_owned(), Some(refresh.to_owned()));

    assert_eq!(
        stored_tokens(&pool, &oauth.seal, &current).await,
        tokens(TOKEN, "refresh-1")
    );
    let expires_later: bool = sqlx::query_scalar(
        "SELECT token_expires_at > now() + interval '7 hours' FROM mappings_web.session",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(expires_later);

    expire_role(&pool).await;
    reply(role(
        TOKEN,
        StatusCode::OK,
        json!({"permissions": {"push": true}}),
    ));
    assert_eq!(resolve().await.unwrap().role, Role::Maintainer);
    assert_eq!(pending(), 0, "a token that is still valid is not renewed");

    expire_role(&pool).await;
    sqlx::query("UPDATE mappings_web.session SET token_expires_at = now() + interval '1 minute'")
        .execute(&pool)
        .await
        .unwrap();
    reply(renewal(
        "refresh-1",
        StatusCode::OK,
        json!({
            "access_token": "renewed-token",
            "expires_in": 28800,
            "refresh_token": "refresh-2",
            "refresh_token_expires_in": 15897600,
            "scope": "",
            "token_type": "bearer",
        }),
    ));
    reply(role(
        "renewed-token",
        StatusCode::OK,
        json!({"permissions": {"admin": true}}),
    ));
    assert_eq!(resolve().await.unwrap().role, Role::Admin);
    assert_eq!(pending(), 0);
    assert_eq!(
        stored_tokens(&pool, &oauth.seal, &current).await,
        tokens("renewed-token", "refresh-2")
    );

    expire_token(&pool).await;
    for (status, body) in [
        (StatusCode::BAD_GATEWAY, json!({})),
        (StatusCode::OK, json!({"access_token":"incomplete"})),
        (
            StatusCode::OK,
            json!({"access_token":"incomplete","expires_in":28800}),
        ),
        (
            StatusCode::OK,
            json!({"access_token":"bad","refresh_token":"","expires_in":28800}),
        ),
        (
            StatusCode::OK,
            json!({"access_token":"bad","refresh_token":"new","expires_in":0}),
        ),
    ] {
        expire_role(&pool).await;
        reply(renewal("refresh-2", status, body));
        assert_eq!(resolve().await.unwrap().role, Role::Admin);
        assert_eq!(pending(), 0);
        assert_eq!(
            stored_tokens(&pool, &oauth.seal, &current).await,
            tokens("renewed-token", "refresh-2")
        );
    }

    expire_role(&pool).await;
    reply(renewal(
        "refresh-2",
        StatusCode::OK,
        json!({
            "error": "bad_refresh_token",
            "error_description": "The refresh token passed is incorrect or expired.",
        }),
    ));
    assert!(resolve().await.is_none());
    assert_eq!(pending(), 0);
    assert_eq!(sessions(&pool).await, 0);
}

#[test]
fn logout_during_renewal_does_not_authorize_the_in_flight_request() {
    with_database(async |pool| {
        let (api, oauth, replies) = mock().await;
        let current = start(&pool, &oauth, None, Some("refresh")).await;
        expire_role(&pool).await;
        expire_token(&pool).await;
        let pause = Arc::new(Barrier::new(2));
        replies.lock().unwrap().push_back(Reply {
            pause: Some(pause.clone()),
            ..renewal(
                "refresh",
                StatusCode::OK,
                json!({"access_token":"new","refresh_token":"rotated","expires_in":28800}),
            )
        });
        let resolve =
            || session::resolve(&pool, &api, &oauth, &Admins::Repository, current.clone());
        let logout = async {
            pause.wait().await;
            assert!(resolve().await.unwrap().is_some());
            session::end(&pool, &current).await.unwrap();
            pause.wait().await;
        };
        let (account, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(resolve(), logout)
        })
        .await
        .unwrap();
        assert!(account.unwrap().is_none());
        assert_eq!(sessions(&pool).await, 0);
    });
}
