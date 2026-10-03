use std::{io::Write, net::TcpListener, thread};

use serde_json::Value;
use trakkin_mappings_source::{
    Mode, Source,
    storage::PostgresStore,
    testing::{Database, Reply, read_request, server, write_reply},
};

use super::fixtures::gzip_bytes;
use crate::Tmdb;

fn exports() -> Vec<Reply> {
    [
        ("movie_ids_01_02_1970", vec![1, 2]),
        ("adult_movie_ids_01_02_1970", vec![4]),
        ("tv_series_ids_01_02_1970", vec![3]),
        ("adult_tv_series_ids_01_02_1970", vec![5]),
    ]
    .into_iter()
    .map(|(expected, ids)| Reply {
        status: 200,
        body: gzip_bytes(&ids),
        expected,
    })
    .collect()
}

fn complete_catalogue(endpoint: &str) {
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), Tmdb::DOMAINS, endpoint, endpoint).unwrap();
    let database = Database::start();
    let mut store =
        PostgresStore::connect(database.url.as_str(), "org.themoviedb", Tmdb::DOMAINS).unwrap();
    store.begin().unwrap();
    let mut inventory = store.run_inventory("exports").unwrap();
    let mut cursor = Value::Null;
    let mut keys = Vec::new();
    loop {
        let page = provider
            .inventory_discovery()
            .unwrap()
            .discover_inventory(
                trakkin_mappings_source::inventory::InventoryDiscoveryRequest {
                    mode: Mode::Full,
                    watermark: None,
                    cursor: &cursor,
                    until: 172800,
                },
                &mut inventory,
            )
            .unwrap();
        keys.extend(page.changes.iter().map(|change| change.key().to_owned()));
        let Some(next) = page.next else {
            break;
        };
        cursor = next;
    }
    assert_eq!(keys, ["movie:1", "movie:2", "movie:4", "tv:3", "tv:5"]);
    assert_eq!(provider.request_counter().unwrap().used(), 5);
}

#[test]
fn full_catalogue_recovers_from_an_interrupted_export_body() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        assert!(read_request(&mut stream).contains("/movie_ids_01_02_1970.json.gz"));
        let body = gzip_bytes(&[9001]);
        write!(
            stream,
            "HTTP/1.1 200 Mock\r\nContent-Type: application/gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        stream.write_all(&body[..body.len() - 4]).unwrap();
        drop(stream);
        for reply in exports() {
            let (mut stream, _) = listener.accept().unwrap();
            assert!(read_request(&mut stream).contains(reply.expected));
            write_reply(&mut stream, reply, "0");
        }
    });
    complete_catalogue(&endpoint);
    handle.join().unwrap();
}

#[test]
fn full_catalogue_recovers_from_an_export_checksum_mismatch() {
    let mut corrupt = gzip_bytes(&[9001]);
    let checksum = corrupt.len() - 8;
    corrupt[checksum] ^= 1;
    let mut replies = vec![Reply {
        status: 200,
        body: corrupt,
        expected: "/movie_ids_01_02_1970.json.gz",
    }];
    replies.extend(exports());
    let (endpoint, handle) = server(replies);
    complete_catalogue(&endpoint);
    handle.join().unwrap();
}
