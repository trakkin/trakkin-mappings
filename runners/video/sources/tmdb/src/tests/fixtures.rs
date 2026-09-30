use std::io::Write;

use flate2::{Compression, write::GzEncoder};
use serde_json::json;
use trakkin_mappings_source::testing::Reply;

pub fn gzip_bytes(ids: &[u64]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    for id in ids {
        writeln!(encoder, "{}", json!({"id":id})).unwrap();
    }
    encoder.finish().unwrap()
}

pub fn export(expected: &'static str, ids: &[u64]) -> Reply {
    Reply {
        status: 200,
        body: gzip_bytes(ids),
        expected,
    }
}
