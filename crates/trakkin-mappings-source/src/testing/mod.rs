mod conformance;
mod fetch;
pub mod fixture;
mod http;
mod postgres;
mod records;

pub use conformance::conformance;
pub use fetch::{FetchPayloads, fetch, fetch_many};
pub use http::{Reply, read_request, reply, server, write_reply};
pub use postgres::Database;
pub use records::{publish, publish_source, record};

#[test]
fn fixture_sources_conform_and_round_trip_through_the_item_tables() {
    conformance(&fixture::SOURCES);
}
