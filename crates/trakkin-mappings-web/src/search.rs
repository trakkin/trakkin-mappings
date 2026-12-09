use std::time::{Duration, Instant};

use trakkin_mappings_discovery::proposals;
use trakkin_mappings_index::mapping_fields;
use trakkin_mappings_language::Digest;
use trakkin_mappings_source::storage::{
    filters::{Filters, Schema, search_term},
    native_search::{self, SearchCursor},
};

use crate::{
    response::{WebError, WebResult},
    state::App,
};

pub(crate) enum Table {
    Catalog,
    Mappings,
    Suggestions,
}

pub(crate) struct TableSearch<'a> {
    pub term: &'a str,
    pub sources: Vec<String>,
    pub hints: Schema,
    pub filters: Result<Filters, String>,
}

pub(crate) fn page_size(limit: Option<u32>) -> u32 {
    limit.unwrap_or(35).clamp(1, 100)
}

pub(crate) async fn timed<T>(
    view: &str,
    term: &str,
    filter: &str,
    cursor: &str,
    query: impl Future<Output = T>,
) -> T {
    let start = Instant::now();
    let result = query.await;
    let elapsed = start.elapsed();
    if elapsed >= Duration::from_secs(1) {
        eprintln!(
            "Slow search: view={view} elapsed_ms={} text={} filtered={} paged={}",
            elapsed.as_millis(),
            !term.is_empty(),
            !filter.is_empty(),
            !cursor.is_empty()
        );
    }
    result
}

impl Table {
    pub async fn search<'a>(
        self,
        app: &App,
        text: &'a str,
        raw: &str,
    ) -> WebResult<TableSearch<'a>> {
        let term = search_term(text).map_err(WebError::bad)?;
        let sources = app.catalog.sources().await?;
        let observed = app.catalog.observed_fields().await?;
        let mut fields = match self {
            Self::Catalog => native_search::fields(&sources, &observed.domains),
            Self::Mappings => mapping_fields(&sources),
            Self::Suggestions => proposals::fields(&sources, app.auto_publish()),
        };
        fields.extend(observed.metadata);
        Ok(TableSearch {
            term,
            sources,
            filters: Filters::parse(raw, &fields),
            hints: Schema::new(fields),
        })
    }
}

pub(crate) fn native_cursor(raw: &str) -> WebResult<Option<SearchCursor>> {
    if raw.is_empty() {
        return Ok(None);
    }
    serde_json::from_str(raw).map(Some).map_err(WebError::bad)
}

pub(crate) fn digest_cursor(raw: &str) -> WebResult<Option<Digest>> {
    if raw.is_empty() {
        return Ok(None);
    }
    raw.parse().map(Some).map_err(WebError::bad)
}
