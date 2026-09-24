mod conformance;
mod fetch;
pub mod fixture;
mod http;
mod postgres;
mod records;

pub use conformance::conformance;
pub use fetch::{fetch, fetch_many};
pub use http::{Reply, read_request, reply, server, write_reply};
pub use postgres::Database;
pub use records::{publish, record};

#[test]
fn fixture_sources_project_their_fixtures() {
    conformance(&fixture::SOURCES);
}
