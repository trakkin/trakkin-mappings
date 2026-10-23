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
use trakkin_mappings_source::testing::Database;
use trakkin_web::PublicUrl;

use super::{Admins, OAuth, Role, hash, seal::Seal, session};
use crate::github::{Api, Identity, Repository};

const ACCOUNT: i64 = 7;
const TOKEN: &str = "sign-in-token";

struct Reply {
    path: &'static str,
    authorization: String,
    status: StatusCode,
    body: Value,
}

type Replies = Arc<Mutex<VecDeque<Reply>>>;

async fn github(State(replies): State<Replies>, request: Request) -> Response {
    let reply = replies
        .lock()
        .unwrap()
        .pop_front()
        .expect("unexpected GitHub request");
    assert_eq!(request.uri().path(), reply.path);
    assert_eq!(request.method(), Method::GET);
    assert_eq!(request.headers()["authorization"], reply.authorization);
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
        authorization: format!("Bearer {token}"),
        status,
        body,
    }
}

async fn start(pool: &PgPool, oauth: &OAuth, replaced: Option<&str>) -> String {
    let identity = Identity {
        id: ACCOUNT,
        login: "octocat".into(),
    };
    let secret = session::start(
        pool,
        &oauth.seal,
        replaced,
        &identity,
        Role::Maintainer,
        TOKEN,
    )
    .await
    .unwrap();
    hash(&secret)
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
fn sealed_tokens_are_bound_to_secret_and_session() {
    let seal = Seal::derive("client-secret");
    let sealed = seal.seal("session", TOKEN).unwrap();
    assert!(
        !sealed
            .windows(TOKEN.len())
            .any(|bytes| bytes == TOKEN.as_bytes())
    );
    assert_eq!(seal.open("session", &sealed).as_deref(), Some(TOKEN));
    assert!(seal.open("other", &sealed).is_none());
    assert!(seal.open("session", &sealed[..20]).is_none());
    let rotated = Seal::derive("rotated-client-secret");
    assert!(rotated.open("session", &sealed).is_none());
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
    let first = start(&pool, &oauth, None).await;
    let current = start(&pool, &oauth, Some(&first)).await;
    assert_eq!(sessions(&pool).await, 1);

    let resolve = async |admins: &Admins| {
        session::resolve(&pool, &api, &oauth, admins, current.clone())
            .await
            .unwrap()
    };
    let repository = Admins::Repository;

    let fresh = resolve(&repository).await.unwrap();
    assert_eq!((fresh.id, fresh.role), (ACCOUNT, Role::Maintainer));
    assert!(!fresh.can_administer());

    expire_role(&pool).await;
    reply(StatusCode::OK, json!({"permissions": {"admin": true}}));
    let promoted = resolve(&repository).await.unwrap();
    assert_eq!(promoted.role, Role::Admin);
    assert!(promoted.can_administer());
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
    assert!(!stale.can_administer());
    assert!(!resolve(&repository).await.unwrap().can_administer());
    assert_eq!(pending(), 0);

    expire_role(&pool).await;
    reply(StatusCode::NOT_FOUND, json!({}));
    assert_eq!(resolve(&repository).await.unwrap().role, Role::Contributor);

    expire_role(&pool).await;
    reply(StatusCode::UNAUTHORIZED, json!({}));
    assert!(resolve(&repository).await.is_none());
    assert_eq!(sessions(&pool).await, 0);
}
