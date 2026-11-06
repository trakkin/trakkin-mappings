use std::{
    io::Write,
    net::{TcpListener, TcpStream},
    sync::mpsc,
    thread,
    time::Duration,
};

use flate2::{Compression, write::GzEncoder};
use serde_json::json;
use trakkin_mappings_source::{
    FetchRequest, Source,
    testing::{self, FetchPayloads, Reply, fetch, read_request, reply, write_reply},
};

use super::fixtures::{batch, detail_request, provider, requests};
use crate::Media;

#[test]
fn detail_batch_retries_count_as_http_attempts() {
    let (endpoint, handle) = testing::server(vec![
        Reply {
            status: 429,
            expected: "/anime/bulk?ids=1%2C2&",
            body: b"{}".to_vec(),
        },
        reply("/anime/bulk?ids=1%2C2&", batch("anime", &[1, 2])),
    ]);
    let mut source = provider(&endpoint, Media::Anime);
    assert_eq!(
        source
            .fetch_payloads(&requests(&["anime:1", "anime:2"]))
            .unwrap()
            .len(),
        2
    );
    assert_eq!(source.request_counter().unwrap().used(), 2);
    handle.join().unwrap();
}

#[test]
fn truncated_detail_bodies_are_retried() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(detail_request(&read_request(&mut stream)).1, [1]);
        stream
            .write_all(b"HTTP/1.1 200 Mock\r\nContent-Length: 500\r\nConnection: close\r\n\r\n{")
            .unwrap();
        drop(stream);
        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(detail_request(&read_request(&mut stream)).1, [1]);
        write_reply(&mut stream, reply("", batch("anime", &[1])), "0");
    });
    let mut source = provider(&endpoint, Media::Anime);
    let payload = fetch(&mut source, "anime:1").unwrap().unwrap();
    assert_eq!(payload["mal_id"], 1);
    assert_eq!(source.request_counter().unwrap().used(), 2);
    server.join().unwrap();
}

fn write_oversized_response(stream: &mut TcpStream) {
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    let block = vec![b' '; 1024 * 1024];
    for _ in 0..33 {
        gzip.write_all(&block).unwrap();
    }
    let body = gzip.finish().unwrap();
    write!(
        stream,
        "HTTP/1.1 200 Mock\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .unwrap();
    stream.write_all(&body).unwrap();
}

#[test]
fn oversized_decompressed_single_record_bodies_are_not_retried() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(detail_request(&read_request(&mut stream)).1, [1]);
        write_oversized_response(&mut stream);
    });
    let mut source = provider(&endpoint, Media::Anime);
    let error = fetch(&mut source, "anime:1").unwrap_err();
    assert!(error.to_string().contains("JSON response exceeds"));
    assert_eq!(source.request_counter().unwrap().used(), 1);
    server.join().unwrap();
}

#[test]
fn oversized_bulk_responses_are_split_instead_of_retried() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(detail_request(&read_request(&mut stream)).1, [2, 1]);
        write_oversized_response(&mut stream);
        for id in [2, 1] {
            let (mut stream, _) = listener.accept().unwrap();
            assert_eq!(detail_request(&read_request(&mut stream)).1, [id]);
            write_reply(&mut stream, reply("", batch("anime", &[id])), "0");
        }
    });
    let mut source = provider(&endpoint, Media::Anime);
    let records = source
        .fetch_payloads(&requests(&["anime:2", "anime:1"]))
        .unwrap();
    assert_eq!(records[0].as_ref().unwrap()["mal_id"], 2);
    assert_eq!(records[1].as_ref().unwrap()["mal_id"], 1);
    assert_eq!(source.request_counter().unwrap().used(), 3);
    server.join().unwrap();
}

fn anime_requests(count: u64) -> Vec<FetchRequest> {
    (1..=count)
        .rev()
        .map(|identifier| FetchRequest {
            key: format!("anime:{identifier}"),
            descriptor: json!({}),
        })
        .collect()
}

fn next_batch(listener: &TcpListener) -> (TcpStream, Vec<u64>) {
    let (mut stream, _) = listener.accept().unwrap();
    let (domain, identifiers) = detail_request(&read_request(&mut stream));
    assert_eq!(domain, "anime");
    (stream, identifiers)
}

#[test]
fn out_of_order_batch_responses_preserve_the_requested_order() {
    let requests = anime_requests(125);
    let count = requests.len();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut first, first_ids) = next_batch(&listener);
        let (mut second, second_ids) = next_batch(&listener);
        write_reply(&mut second, reply("", batch("anime", &second_ids)), "0");
        write_reply(&mut first, reply("", batch("anime", &first_ids)), "0");
        let mut received = first_ids.len() + second_ids.len();
        while received < count {
            let (mut stream, identifiers) = next_batch(&listener);
            received += identifiers.len();
            write_reply(&mut stream, reply("", batch("anime", &identifiers)), "0");
        }
    });
    let records = provider(&endpoint, Media::Anime)
        .fetch_payloads(&requests)
        .unwrap();
    let keys = records
        .iter()
        .map(|record| format!("anime:{}", record.as_ref().unwrap()["mal_id"]))
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        requests
            .into_iter()
            .map(|request| request.key)
            .collect::<Vec<_>>()
    );
    server.join().unwrap();
}

#[test]
fn failed_batches_cancel_stalled_requests() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (release, released) = mpsc::channel();
    let server = thread::spawn(move || {
        let (pending, _) = next_batch(&listener);
        let (mut stream, _) = next_batch(&listener);
        write_reply(
            &mut stream,
            Reply {
                status: 401,
                body: b"{}".to_vec(),
                expected: "",
            },
            "0",
        );
        released.recv().unwrap();
        drop(pending);
    });
    let (result, finished) = mpsc::channel();
    let caller = thread::spawn(move || {
        let error = provider(&endpoint, Media::Anime)
            .fetch_payloads(&anime_requests(150))
            .unwrap_err();
        result.send(error.to_string()).unwrap();
    });

    let error = finished
        .recv_timeout(Duration::from_secs(5))
        .expect("the caller should see the failure while the first request is still pending");
    assert!(error.contains("HTTP 401"));
    release.send(()).unwrap();
    server.join().unwrap();
    caller.join().unwrap();
}
