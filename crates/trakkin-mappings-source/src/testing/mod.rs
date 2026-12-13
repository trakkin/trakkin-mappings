mod conformance;
mod fetch;
pub mod fixture;
pub mod generated;
mod http;
mod postgres;
mod records;

pub use conformance::conformance;
pub use fetch::{FetchPayloads, fetch, fetch_many};
pub use http::{Reply, read_request, reply, server, write_reply};
pub use postgres::Database;
pub use records::{publish, publish_source, record};

pub fn filter_query(mode: &str, chips: &[(&str, &str, &[&str])]) -> String {
    use serde_json::json;
    let filters: Vec<_> = chips
        .iter()
        .map(|(field, op, values)| json!({"field":field, "op":op, "values":values}))
        .collect();
    json!({"match":mode, "filters":filters}).to_string()
}

#[test]
fn fixture_sources_conform_and_round_trip_through_the_item_tables() {
    conformance(&fixture::SOURCES);
}
