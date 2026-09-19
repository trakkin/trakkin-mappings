use trakkin_mappings_language::Digest;

use crate::response::{WebError, WebResult};

pub(crate) fn page_size(limit: Option<u32>) -> u32 {
    limit.unwrap_or(35).clamp(1, 100)
}

pub(crate) fn digest_cursor(raw: &str) -> WebResult<Option<Digest>> {
    if raw.is_empty() {
        return Ok(None);
    }
    raw.parse().map(Some).map_err(WebError::bad)
}
