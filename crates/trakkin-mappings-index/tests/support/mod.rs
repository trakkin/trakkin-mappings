use sqlx::PgPool;
use trakkin_mappings_index::Index;
use trakkin_mappings_source::testing::Database;

pub fn with_index(check: impl AsyncFnOnce(Index, PgPool)) {
    let database = Database::start();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let pool = PgPool::connect(database.url.as_str()).await.unwrap();
            Index::install(&pool).await.unwrap();
            check(Index::new(pool.clone()), pool).await;
        });
}
