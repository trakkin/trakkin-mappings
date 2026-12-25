use std::sync::Arc;

use anyhow::Result;
use sqlx::PgPool;
use trakkin_mappings_changelog::{Changelog, History};
use trakkin_mappings_corpus::{Agreement, Commit, Location};
use trakkin_mappings_discovery::proposals;
use trakkin_mappings_index::Index;
use trakkin_mappings_source::{
    registry::blocking,
    storage::{ObservationReader, catalog::Catalog, with_observations},
};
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
    pub(crate) changelog: Changelog,
    pub(crate) history: Option<History>,
    pub(crate) proposals: proposals::Store,
    pub(crate) public_url: PublicUrl,
    pub(crate) github: Option<GitHub>,
    pub(crate) maintenance: Option<crate::Maintenance>,
}

pub(crate) struct Indexed {
    pub(crate) revision: Commit,
    pub(crate) instance: String,
    pub(crate) location: Location,
    pub(crate) agreement: Option<Agreement>,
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
            changelog: Changelog::new(pool.clone()),
            history: None,
            proposals: proposals::Store::new(pool.clone()),
            public_url,
            github,
            maintenance: None,
            pool,
            database_url,
        }
    }

    pub(crate) fn auto_publish(&self) -> bool {
        self.maintenance.is_some_and(|config| config.auto_publish)
    }

    pub(crate) async fn indexed(&self) -> WebResult<Option<Indexed>> {
        Ok(self.index.status().await?.and_then(|status| {
            Some(Indexed {
                revision: status.visible?,
                instance: status.instance,
                location: status.location,
                agreement: status.agreement,
            })
        }))
    }

    pub(crate) async fn require_indexed(&self) -> WebResult<Indexed> {
        self.indexed().await?.ok_or_else(|| {
            WebError::unavailable("Contribution requires an indexed reviewed corpus.")
        })
    }

    pub(crate) async fn visible_revision(&self) -> WebResult<Option<Commit>> {
        Ok(self.indexed().await?.map(|indexed| indexed.revision))
    }

    pub(crate) async fn require_revision(&self) -> WebResult<Commit> {
        Ok(self.require_indexed().await?.revision)
    }

    pub(crate) async fn observe<T: Send + 'static>(
        &self,
        read: impl FnOnce(&mut ObservationReader<'_>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let url = self.database_url.clone();
        blocking(move || with_observations(&url, read)).await?
    }
}
