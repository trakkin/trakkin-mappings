use std::sync::Arc;

use sqlx::PgPool;
use trakkin_mappings_corpus::Commit;
use trakkin_mappings_discovery::proposals;
use trakkin_mappings_index::Index;
use trakkin_mappings_source::storage::catalog::Catalog;
use trakkin_web::PublicUrl;

use crate::{
    github::GitHub,
    response::{WebError, WebResult},
};

pub(crate) type WebState = Arc<App>;

pub(crate) struct App {
    pub(crate) pool: PgPool,
    pub(crate) database_url: String,
    pub(crate) catalog: Catalog,
    pub(crate) index: Index,
    pub(crate) proposals: proposals::Store,
    pub(crate) public_url: PublicUrl,
    pub(crate) github: Option<GitHub>,
}

impl App {
    pub(crate) fn new(
        pool: PgPool,
        database_url: String,
        public_url: PublicUrl,
        github: Option<GitHub>,
    ) -> Self {
        Self {
            catalog: Catalog::new(pool.clone()),
            index: Index::new(pool.clone()),
            proposals: proposals::Store::new(pool.clone()),
            public_url,
            github,
            pool,
            database_url,
        }
    }

    pub(crate) async fn visible_revision(&self) -> WebResult<Option<Commit>> {
        Ok(self.index.status().await?.and_then(|status| status.visible))
    }

    pub(crate) async fn require_revision(&self) -> WebResult<Commit> {
        self.visible_revision().await?.ok_or_else(|| {
            WebError::unavailable("Contribution requires an indexed reviewed corpus.")
        })
    }
}
