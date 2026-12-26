use std::sync::Barrier;

use super::*;

#[test]
fn export_decodes_every_member_and_bounds_both_byte_counts() {
    let member = |bytes: &[u8]| {
        let mut writer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        writer.write_all(bytes).unwrap();
        writer.finish().unwrap()
    };
    let mut input = member(b"first");
    input.extend(member(b"second"));
    let mut output = Vec::new();
    copy_gzip_export(input.as_slice(), &mut output, input.len() as u64, 11).unwrap();
    assert_eq!(output, b"firstsecond");
    let expanded =
        copy_gzip_export(input.as_slice(), &mut Vec::new(), input.len() as u64, 10).unwrap_err();
    assert!(matches!(
        expanded.downcast_ref(),
        Some(BodyLimit("decompressed export"))
    ));
    let compressed = copy_gzip_export(
        input.as_slice(),
        &mut Vec::new(),
        (input.len() - 1) as u64,
        11,
    )
    .unwrap_err();
    assert!(matches!(
        compressed.downcast_ref(),
        Some(BodyLimit("compressed export"))
    ));
    input.pop();
    assert!(copy_gzip_export(input.as_slice(), &mut Vec::new(), input.len() as u64, 11).is_err());
}

#[test]
fn file_exports_reject_oversized_partial_or_unrequested_not_modified_responses() {
    use crate::testing::{Reply, server};

    let http = Http::new(Duration::ZERO).unwrap();
    for status in [200, 206, 304, 404] {
        let (url, handle) = server(vec![Reply {
            status,
            expected: "GET / ",
            body: b"large".to_vec(),
        }]);
        let error = http
            .file_export("export", http.client.get(url), 4, None)
            .unwrap_err();
        if status == 200 {
            assert!(error.is::<BodyLimit>());
        } else {
            assert_eq!(
                error
                    .downcast_ref::<HttpStatusError>()
                    .unwrap()
                    .status()
                    .as_u16(),
                status
            );
        }
        handle.join().unwrap();
    }
}

#[test]
fn synchronous_export_retries_and_streams_multiple_gzip_members() {
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
    };

    let mut compressed = Vec::new();
    for bytes in [b"first".as_slice(), b"second".as_slice()] {
        let mut writer =
            flate2::write::GzEncoder::new(&mut compressed, flate2::Compression::fast());
        writer.write_all(bytes).unwrap();
        writer.finish().unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/export", listener.local_addr().unwrap());
    std::thread::scope(|scope| {
        scope.spawn(move || {
            for retry in [true, false] {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("fixture did not receive an export request: {error}"),
                    }
                };
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut reader = BufReader::new(&stream);
                for line in (&mut reader).lines() {
                    if line.unwrap().is_empty() { break; }
                }
                if retry {
                    stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                } else {
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", compressed.len()).unwrap();
                    stream.write_all(&compressed).unwrap();
                }
            }
        });
        let http = Http::new(Duration::ZERO).unwrap();
        let file = http
            .gzip_export("GET /export", http.client.get(url))
            .unwrap();
        assert_eq!(std::fs::read(file.path()).unwrap(), b"firstsecond");
        assert_eq!(http.requests.used(), 2);
        assert_eq!(http.requests.endpoints()["GET /export"], 2);
    });
}

#[test]
fn cooldown_cannot_extend_the_operation_budget() {
    let http = Http::new(Duration::ZERO).unwrap();
    let now = Instant::now();
    http.pacing
        .defer_until(now + Duration::from_secs(30))
        .unwrap();
    assert!(http.wait_for_slot(now + Duration::from_secs(1)).is_err());
    assert_eq!(http.requests.used(), 0);
}

#[tokio::test(start_paused = true)]
async fn async_slots_share_spacing_and_retry_after_within_the_budget() {
    let pacing = Pacing::new(Duration::from_secs(2));
    let mut budget = RetryBudget::new();
    let first = pacing.wait_for_slot(budget.deadline).await.unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("retry-after", "5".parse().unwrap());
    budget
        .apply_retry_after(
            0,
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            &headers,
            &reqwest::Url::parse("http://127.0.0.1").unwrap(),
            &pacing,
        )
        .unwrap();
    assert_eq!(budget.delay().unwrap(), Duration::from_secs(5));
    assert!(
        pacing
            .wait_for_slot(first + Duration::from_secs(3))
            .await
            .is_err()
    );
    let (left, right) = tokio::join!(
        pacing.wait_for_slot(budget.deadline),
        pacing.wait_for_slot(budget.deadline),
    );
    let mut slots = [left.unwrap(), right.unwrap()];
    slots.sort();
    assert!(slots[0].duration_since(first) >= Duration::from_secs(5));
    assert!(slots[1].duration_since(slots[0]) >= Duration::from_secs(2));
}

#[test]
fn cloned_clients_share_request_spacing_and_cooldowns() {
    let interval = Duration::from_millis(2);
    let http = Http::new(interval).unwrap();
    let clients = [http.clone(), http.clone(), http.clone(), http.clone()];
    let barrier = Barrier::new(clients.len());
    let mut slots = std::thread::scope(|scope| {
        let workers = clients
            .iter()
            .map(|client| {
                scope.spawn(|| {
                    barrier.wait();
                    client.wait_for_slot(Instant::now() + RETRY_BUDGET).unwrap()
                })
            })
            .collect::<Vec<_>>();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>()
    });
    slots.sort();
    assert!(
        slots
            .windows(2)
            .all(|pair| pair[1].duration_since(pair[0]) >= interval)
    );
    let deadline = Instant::now() + interval;
    http.pacing.defer_until(deadline).unwrap();
    assert!(
        clients[0]
            .wait_for_slot(Instant::now() + RETRY_BUDGET)
            .unwrap()
            >= deadline
    );
}

#[test]
fn concurrent_unpaced_clients_observe_the_same_cooldown() {
    let http = Http::new(Duration::ZERO).unwrap();
    let clients = [http.clone(), http.clone(), http.clone(), http.clone()];
    let barrier = Barrier::new(clients.len());
    let deadline = Instant::now() + Duration::from_millis(20);
    http.pacing.defer_until(deadline).unwrap();
    std::thread::scope(|scope| {
        let workers: Vec<_> = clients
            .iter()
            .map(|client| {
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    client.wait_for_slot(Instant::now() + RETRY_BUDGET).unwrap()
                })
            })
            .collect();
        for worker in workers {
            assert!(worker.join().unwrap() >= deadline);
        }
    });
}
