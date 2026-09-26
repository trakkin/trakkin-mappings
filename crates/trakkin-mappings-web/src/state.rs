use std::sync::Arc;

use sqlx::PgPool;
use trakkin_mappings_index::Index;
use trakkin_mappings_source::storage::catalog::Catalog;
use trakkin_web::PublicUrl;

pub(crate) type WebState = Arc<App>;

pub(crate) struct App {
    pub(crate) pool: PgPool,
    pub(crate) catalog: Catalog,
    pub(crate) index: Index,
    pub(crate) public_url: PublicUrl,
}

impl App {
    pub(crate) fn new(pool: PgPool, public_url: PublicUrl) -> Self {
        Self {
            catalog: Catalog::new(pool.clone()),
            index: Index::new(pool.clone()),
            public_url,
            pool,
        }
    }
}
