use sqlx::PgPool;
use trakkin_mappings_source::testing::Database;

use super::{hash, session};
use crate::github::Identity;

async fn start(pool: &PgPool, replaced: Option<&str>) -> String {
    let identity = Identity {
        id: 7,
        login: "octocat".into(),
    };
    hash(&session::start(pool, replaced, &identity).await.unwrap())
}

#[test]
fn signing_in_replaces_the_previous_session() {
    let database = Database::start();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let pool = PgPool::connect(database.url.as_str()).await.unwrap();
            sqlx::migrate!().run(&pool).await.unwrap();
            let resolve = async |session: &str| {
                session::resolve(&pool, session.to_owned())
                    .await
                    .unwrap()
                    .map(|account| (account.id, account.login))
            };
            let first = start(&pool, None).await;
            assert_eq!(resolve(&first).await, Some((7, "octocat".into())));
            let current = start(&pool, Some(&first)).await;
            assert!(resolve(&first).await.is_none());
            assert!(resolve(&current).await.is_some());

            sqlx::query("UPDATE mappings_web.session SET expires_at = now()")
                .execute(&pool)
                .await
                .unwrap();
            assert!(resolve(&current).await.is_none());

            let last = start(&pool, None).await;
            session::end(&pool, &last).await.unwrap();
            assert!(resolve(&last).await.is_none());
        });
}
