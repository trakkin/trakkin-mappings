use trakkin_mappings_language::Digest;
use trakkin_mappings_source::storage::native_search::SearchCursor;

use crate::response::{WebError, WebResult};

pub(crate) fn page_size(limit: Option<u32>) -> u32 {
    limit.unwrap_or(35).clamp(1, 100)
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
