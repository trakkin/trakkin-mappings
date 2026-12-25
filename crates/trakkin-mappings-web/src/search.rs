use std::time::{Duration, Instant};

use anyhow::Result;
use serde::Deserialize;
use trakkin_mappings_index::LINKS;
use trakkin_mappings_source::storage::{
    filters::{Field, Filters, Schema, fields, search_term},
    search::Search,
};

use crate::{
    response::{WebError, WebResult},
    state::App,
};

#[derive(Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct SearchQuery {
    #[serde(default)]
    #[param(required = false)]
    q: String,
    #[serde(default)]
    #[param(required = false)]
    filter: String,
    source: Option<String>,
    /// Selects entries that aren't mapped to this source, or not to any with `any`.
    unmapped: Option<String>,
    #[serde(default)]
    #[param(required = false)]
    pub cursor: String,
    limit: Option<u32>,
}

pub(crate) fn page_size(limit: Option<u32>) -> u32 {
    limit.unwrap_or(35).clamp(1, 100)
}

impl SearchQuery {
    pub fn size(&self) -> u32 {
        page_size(self.limit)
    }

    pub fn term(&self) -> &str {
        self.q.trim()
    }

    pub fn cursor<T: std::str::FromStr<Err: ToString>>(&self) -> WebResult<Option<T>> {
        (!self.cursor.is_empty())
            .then(|| self.cursor.parse().map_err(WebError::bad))
            .transpose()
    }

    pub async fn prepare(
        &self,
        app: &App,
        more: Vec<Field>,
    ) -> WebResult<(Schema, Result<Search<'_>, String>)> {
        let term = search_term(&self.q).map_err(WebError::bad)?;
        let sources = app.catalog.sources().await?;
        let observed = app.catalog.observed_fields().await?;
        let mut fields = fields(&sources, &observed.types);
        fields.extend(more);
        fields.extend(observed.metadata);
        let search = Filters::parse(&self.filter, &fields).map(|mut filters| {
            if let Some(source) = &self.source {
                filters = filters.from_source(source.clone());
            }
            if let Some(source) = &self.unmapped {
                filters = filters.unmapped((source != "any").then(|| source.clone()));
            }
            Search {
                term,
                filters,
                links: LINKS,
            }
        });
        Ok((Schema::new(fields), search))
    }

    /// Runs a search, which fails with a message for the reader if it can't be answered.
    pub async fn run<T>(
        &self,
        view: &str,
        search: impl Future<Output = Result<Result<T>, String>>,
    ) -> WebResult<Result<T, String>> {
        let start = Instant::now();
        let result = search.await;
        let elapsed = start.elapsed();
        if elapsed >= Duration::from_secs(1) {
            eprintln!(
                "Slow search: view={view} elapsed_ms={} text={} filtered={} paged={}",
                elapsed.as_millis(),
                !self.q.is_empty(),
                !self.filter.is_empty(),
                !self.cursor.is_empty()
            );
        }
        match result {
            Ok(Err(error)) if timed_out(&error) => Ok(Err(
                "This search took too long. Add a filter or another word.".into(),
            )),
            Ok(found) => Ok(Ok(found?)),
            Err(message) => Ok(Err(message)),
        }
    }
}

fn timed_out(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<sqlx::Error>()
        .and_then(sqlx::Error::as_database_error)
        .and_then(|error| error.code())
        .is_some_and(|code| code == "57014")
}
