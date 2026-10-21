use std::sync::Arc;

use sqlx::PgPool;
use trakkin_mappings_index::Index;
use trakkin_mappings_source::storage::catalog::Catalog;
use trakkin_web::PublicUrl;

use crate::github::GitHub;

pub(crate) type WebState = Arc<App>;

pub(crate) struct App {
    pub(crate) pool: PgPool,
    pub(crate) catalog: Catalog,
    pub(crate) index: Index,
    pub(crate) public_url: PublicUrl,
    pub(crate) github: Option<GitHub>,
}

impl App {
    pub(crate) fn new(pool: PgPool, public_url: PublicUrl, github: Option<GitHub>) -> Self {
        Self {
            catalog: Catalog::new(pool.clone()),
            index: Index::new(pool.clone()),
            public_url,
            github,
            pool,
        }
    }
}
