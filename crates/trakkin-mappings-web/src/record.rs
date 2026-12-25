use trakkin_mappings_language::{Digest, Limits, Record};

use crate::response::{WebError, WebResult};

pub(crate) const RECORD_LIMITS: Limits = Limits {
    records: 1,
    bytes: 65_536,
    selections_per_record: 256,
};

pub(crate) fn parse_record(text: &str) -> WebResult<Record> {
    trakkin_mappings_language::parse_record(text, RECORD_LIMITS).map_err(WebError::bad)
}

/// Reads up to `limit` digests, separated by commas.
pub(crate) fn parse_digests(text: &str, limit: usize) -> WebResult<Vec<Digest>> {
    text.split(',')
        .take(limit)
        .map(str::parse)
        .collect::<Result<_, _>>()
        .map_err(WebError::bad)
}
