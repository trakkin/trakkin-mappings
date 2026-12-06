use std::{
    fmt,
    fs::File,
    io::{self, Read, Seek, Write},
    ops::Deref,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, bail};
use flate2::read::MultiGzDecoder;
use futures_util::TryStreamExt;
use reqwest::{Client, RequestBuilder, Response};
use serde_json::Value;
use tempfile::NamedTempFile;
use tokio::{runtime::Runtime, time::Instant};
use tokio_util::io::{StreamReader, SyncIoBridge};

use crate::coordination::Permit;

const JSON_BYTES: u64 = 32 * 1024 * 1024;
const COMPRESSED_EXPORT_BYTES: u64 = 128 * 1024 * 1024;
const EXPORT_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_REQUEST_ATTEMPTS: usize = 6;
const MAX_RETRY_DELAY: Duration = Duration::from_secs(120);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(90);
const RETRY_BUDGET: Duration = Duration::from_secs(240);
const USER_AGENT: &str = "trakkin-mappings-source/1";

#[derive(Debug)]
pub struct BodyLimit(&'static str);

#[derive(Debug)]
pub enum FileExport {
    NotModified,
    Downloaded {
        file: NamedTempFile,
        etag: Option<String>,
    },
}

#[derive(Debug)]
pub struct HttpStatusError(reqwest::StatusCode);

#[derive(Clone)]
pub struct Http {
    runtime: Arc<Runtime>,
    transport: AsyncHttp,
}

struct Pacing {
    interval: Duration,
    next: Mutex<Instant>,
}

struct RetryBudget {
    deadline: Instant,
    delay: Duration,
}

#[derive(Clone)]
pub struct AsyncHttp {
    pub client: Client,
    pub requests: crate::RequestCounter,
    pacing: Arc<Pacing>,
    permit: Option<Permit>,
}

impl fmt::Display for BodyLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Upstream {} exceeds its byte limit", self.0)
    }
}

impl std::error::Error for BodyLimit {}

async fn save_export(
    response: Response,
    copy: impl FnOnce(&mut dyn Read, &mut File) -> Result<()> + Send + 'static,
) -> Result<NamedTempFile> {
    tokio::task::spawn_blocking(move || {
        let reader = StreamReader::new(response.bytes_stream().map_err(io::Error::other));
        let mut file = NamedTempFile::new()?;
        copy(&mut SyncIoBridge::new(reader), file.as_file_mut())?;
        file.rewind()?;
        Ok(file)
    })
    .await?
}

fn copy_gzip_export(
    input: impl Read,
    output: &mut impl Write,
    compressed_limit: u64,
    expanded_limit: u64,
) -> Result<()> {
    let mut decoder = MultiGzDecoder::new(input.take(compressed_limit + 1));
    let copied = io::copy(&mut (&mut decoder).take(expanded_limit + 1), output);
    if decoder.get_ref().limit() == 0 {
        return Err(BodyLimit("compressed export").into());
    }
    if copied.context("Download and verify upstream gzip export")? > expanded_limit {
        return Err(BodyLimit("decompressed export").into());
    }
    Ok(())
}

impl fmt::Display for HttpStatusError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "Upstream HTTP {} (response body suppressed)",
            self.0
        )
    }
}

impl std::error::Error for HttpStatusError {}

impl HttpStatusError {
    pub fn status(&self) -> reqwest::StatusCode {
        self.0
    }
}

pub fn is_fatal(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<HttpStatusError>()
        .is_some_and(|error| matches!(error.0.as_u16(), 401 | 403))
}

impl Deref for Http {
    type Target = AsyncHttp;

    fn deref(&self) -> &AsyncHttp {
        &self.transport
    }
}

impl Pacing {
    fn new(interval: Duration) -> Self {
        Self {
            interval,
            next: Mutex::new(Instant::now()),
        }
    }

    async fn wait_for_slot(&self, deadline: Instant) -> Result<Instant> {
        loop {
            let wait = {
                let mut next = self
                    .next
                    .lock()
                    .map_err(|_| anyhow::anyhow!("HTTP limiter poisoned"))?;
                let now = Instant::now();
                anyhow::ensure!(
                    now < deadline && *next < deadline,
                    "Upstream retry budget exhausted while waiting for a request slot"
                );
                if *next <= now {
                    *next = now + self.interval;
                    return Ok(now);
                }
                next.saturating_duration_since(now)
            };
            anyhow::ensure!(
                wait <= MAX_RETRY_DELAY,
                "Upstream cooldown exceeds the acquisition retry budget"
            );
            tokio::time::sleep(wait).await;
        }
    }

    fn defer_until(&self, deadline: Instant) -> Result<()> {
        let mut next = self
            .next
            .lock()
            .map_err(|_| anyhow::anyhow!("HTTP limiter poisoned"))?;
        *next = (*next).max(deadline);
        Ok(())
    }
}

impl RetryBudget {
    fn new() -> Self {
        Self {
            deadline: Instant::now() + RETRY_BUDGET,
            delay: Duration::ZERO,
        }
    }

    fn delay(&self) -> Result<Duration> {
        anyhow::ensure!(
            self.delay < self.deadline.saturating_duration_since(Instant::now()),
            "Upstream retry budget exhausted"
        );
        Ok(self.delay)
    }

    fn timeout(&self, slot: Instant) -> Duration {
        REQUEST_TIMEOUT.min(self.deadline.saturating_duration_since(slot))
    }

    fn apply_retry_after(
        &mut self,
        attempt: usize,
        status: reqwest::StatusCode,
        headers: &reqwest::header::HeaderMap,
        url: &reqwest::Url,
        pacing: &Pacing,
    ) -> Result<()> {
        if let Some(header) = headers
            .get("retry-after")
            .and_then(|header| header.to_str().ok())
        {
            self.delay = header
                .parse::<u64>()
                .map(Duration::from_secs)
                .ok()
                .or_else(|| {
                    httpdate::parse_http_date(header)
                        .ok()
                        .map(|date| date.duration_since(SystemTime::now()).unwrap_or_default())
                })
                .unwrap_or(self.delay);
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            pacing.defer_until(
                Instant::now()
                    .checked_add(self.delay)
                    .context("Upstream retry delay exceeds supported range")?,
            )?;
            eprintln!(
                "Warning: rate limit (HTTP 429) from {}; applying {:.3}s shared cooldown (attempt {}/{MAX_REQUEST_ATTEMPTS})",
                url.host_str().unwrap_or("upstream"),
                self.delay.as_secs_f64(),
                attempt + 1
            );
        }
        if self.delay > MAX_RETRY_DELAY {
            bail!("Upstream requested a retry delay beyond the acquisition retry budget");
        }
        Ok(())
    }
}

fn retryable(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

impl Http {
    pub fn new(interval: Duration) -> Result<Self> {
        Ok(Self {
            runtime: Arc::new(
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .enable_all()
                    .build()?,
            ),
            transport: AsyncHttp::new(interval)?,
        })
    }

    pub fn json(&self, route: &str, request: RequestBuilder) -> Result<Value> {
        self.runtime.block_on(self.transport.json(route, request))
    }

    pub fn json_response(
        &self,
        route: &str,
        request: RequestBuilder,
        accepted: &[u16],
    ) -> Result<(u16, Value)> {
        self.runtime
            .block_on(self.transport.json_response(route, request, accepted))
    }

    pub fn json_optional(&self, route: &str, request: RequestBuilder) -> Result<Option<Value>> {
        self.runtime
            .block_on(self.transport.json_optional(route, request))
    }

    pub fn file_export(
        &self,
        route: &str,
        request: RequestBuilder,
        limit: u64,
        etag: Option<&str>,
    ) -> Result<FileExport> {
        let request = match etag {
            Some(tag) => request.header(reqwest::header::IF_NONE_MATCH, tag),
            None => request,
        };
        self.runtime.block_on(self.transport.send_and_read(
            route,
            request,
            &[304],
            async |response| {
                match response.status() {
                    reqwest::StatusCode::NOT_MODIFIED if etag.is_some() => {
                        return Ok(FileExport::NotModified);
                    }
                    reqwest::StatusCode::OK => {}
                    status => return Err(HttpStatusError(status).into()),
                }
                let etag = response
                    .headers()
                    .get(reqwest::header::ETAG)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned);
                let file = save_export(response, move |input, output| {
                    let mut bounded = input.take(limit.saturating_add(1));
                    if io::copy(&mut bounded, output)? > limit {
                        return Err(BodyLimit("export").into());
                    }
                    Ok(())
                })
                .await?;
                Ok(FileExport::Downloaded { file, etag })
            },
        ))
    }

    pub fn gzip_export(&self, route: &str, request: RequestBuilder) -> Result<NamedTempFile> {
        self.runtime
            .block_on(
                self.transport
                    .send_and_read(route, request, &[], async |response| {
                        if response.status() == reqwest::StatusCode::NOT_FOUND {
                            return Ok(None);
                        }
                        save_export(response, |input, output| {
                            copy_gzip_export(input, output, COMPRESSED_EXPORT_BYTES, EXPORT_BYTES)
                        })
                        .await
                        .map(Some)
                    }),
            )?
            .context("Upstream gzip export not found")
    }

    #[cfg(test)]
    fn wait_for_slot(&self, deadline: Instant) -> Result<Instant> {
        self.runtime.block_on(self.pacing.wait_for_slot(deadline))
    }
}

impl AsyncHttp {
    pub fn new(interval: Duration) -> Result<Self> {
        Ok(Self {
            requests: crate::RequestCounter::default(),
            client: Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .connect_timeout(CONNECT_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(USER_AGENT)
                .build()?,
            pacing: Arc::new(Pacing::new(interval)),
            permit: Permit::current(),
        })
    }

    pub async fn json(&self, route: &str, request: RequestBuilder) -> Result<Value> {
        self.json_optional(route, request)
            .await?
            .context("Discovery endpoint not found")
    }

    pub async fn json_response(
        &self,
        route: &str,
        request: RequestBuilder,
        accepted: &[u16],
    ) -> Result<(u16, Value)> {
        let (status, body) = self
            .send_and_read(route, request, accepted, async |response| {
                let status = response.status().as_u16();
                Ok((status, Self::read_body(response).await?))
            })
            .await?;
        Ok((
            status,
            serde_json::from_slice(&body).context("Decode upstream JSON")?,
        ))
    }

    async fn json_optional(&self, route: &str, request: RequestBuilder) -> Result<Option<Value>> {
        self.send_and_read(route, request, &[], async |response| {
            if response.status() == reqwest::StatusCode::NOT_FOUND {
                Ok(None)
            } else {
                Self::read_body(response).await.map(Some)
            }
        })
        .await?
        .map(|body| serde_json::from_slice(&body).context("Decode upstream JSON"))
        .transpose()
    }

    async fn send_and_read<T>(
        &self,
        route: &str,
        request: RequestBuilder,
        accepted: &[u16],
        read: impl AsyncFn(Response) -> Result<T>,
    ) -> Result<T> {
        let response = self.request(route, request, accepted, read);
        match &self.permit {
            Some(permit) => tokio::select! {
                error = permit.lost() => Err(error),
                result = response => result,
            },
            None => response.await,
        }
    }

    async fn request<T>(
        &self,
        route: &str,
        request: RequestBuilder,
        accepted: &[u16],
        read: impl AsyncFn(Response) -> Result<T>,
    ) -> Result<T> {
        let mut budget = RetryBudget::new();
        for attempt in 0..MAX_REQUEST_ATTEMPTS {
            let delay = budget.delay()?;
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let slot = self.pacing.wait_for_slot(budget.deadline).await?;
            if let Some(permit) = &self.permit {
                permit.check().await?;
            }
            self.requests.record(route);
            let result = request
                .try_clone()
                .context("Clone API request")?
                .timeout(budget.timeout(slot))
                .send()
                .await;
            budget.delay = Duration::from_secs(1 << attempt);
            match result {
                Ok(response) if retryable(response.status()) => budget.apply_retry_after(
                    attempt,
                    response.status(),
                    response.headers(),
                    response.url(),
                    &self.pacing,
                )?,
                Ok(response)
                    if response.status().is_success()
                        || response.status() == reqwest::StatusCode::NOT_FOUND
                        || accepted.contains(&response.status().as_u16()) =>
                {
                    match read(response).await {
                        Ok(result) => return Ok(result),
                        Err(error) if error.is::<BodyLimit>() || error.is::<HttpStatusError>() => {
                            return Err(error);
                        }
                        Err(_) if attempt + 1 < MAX_REQUEST_ATTEMPTS => {}
                        Err(_) => bail!("Upstream response body failed after retries"),
                    }
                }
                Ok(response) => return Err(HttpStatusError(response.status()).into()),
                Err(_) if attempt + 1 < MAX_REQUEST_ATTEMPTS => {}
                Err(_) => bail!("Upstream transport failed after retries"),
            }
        }
        bail!("Upstream retry budget exhausted")
    }

    async fn read_body(mut response: reqwest::Response) -> Result<Vec<u8>> {
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if chunk.len() as u64 > JSON_BYTES - body.len() as u64 {
                return Err(BodyLimit("JSON response").into());
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}

pub fn id(record: &Value, field: &str) -> Result<u64> {
    record[field]
        .as_u64()
        .filter(|id| *id > 0)
        .context("Missing positive upstream record ID")
}

pub fn array<'a>(record: &'a Value, field: &str) -> Result<&'a Vec<Value>> {
    record[field]
        .as_array()
        .context("Missing upstream catalogue array")
}

#[cfg(test)]
mod tests {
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
        let expanded = copy_gzip_export(input.as_slice(), &mut Vec::new(), input.len() as u64, 10)
            .unwrap_err();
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
        assert!(
            copy_gzip_export(input.as_slice(), &mut Vec::new(), input.len() as u64, 11).is_err()
        );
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
}
