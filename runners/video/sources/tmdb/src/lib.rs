mod inventory;
mod projection;

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, TimeDelta};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tempfile::NamedTempFile;
use trakkin_mappings_source::{
    Acquired, Acquisition, AcquisitionRequest, Discovered, FetchRequest, Mode, Page,
    RequestCounter, Resume, Snapshot, Source, TaskDescriptor,
    http::{self, Http, array, id},
    inventory::InventoryDiscovery,
    parallel_map,
    registry::{Attribution, SourceDefinition, numeric_key, required_env},
};

pub const DEFINITION: SourceDefinition = SourceDefinition {
    namespace: Tmdb::NAMESPACE,
    icon_url: Some("https://cdn.jsdelivr.net/gh/homarr-labs/dashboard-icons/svg/tmdb.svg"),
    attribution: Some(Attribution {
        name: "TMDB",
        url: "https://www.themoviedb.org",
        note: "This product uses the TMDB API but is not endorsed or certified by TMDB.",
    }),
    domains: Tmdb::DOMAINS,
    open: || {
        Ok(Box::new(Tmdb::new(required_env(
            "TRAKKIN_MAPPINGS_SOURCE_TMDB_TOKEN",
        )?)?))
    },
    record_key: numeric_key,
    projection: &projection::NativeProjection,
    projection_id: "video",
    projection_revision: 1,
};

const MAX_CHANGE_PAGES: u64 = 500;
const EXPORTS: [&str; 2] = ["movie_ids", "adult_movie_ids"];

pub struct Tmdb {
    http: Http,
    token: String,
    endpoint: String,
    exports: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ChangesCursor {
    page: u64,
    start: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<i64>,
}

impl ChangesCursor {
    fn first(start: i64) -> Self {
        Self {
            page: 1,
            start,
            end: None,
        }
    }
}

impl Tmdb {
    pub(crate) const NAMESPACE: &str = "org.themoviedb";
    pub const DOMAINS: &[&str] = &["movie"];

    pub fn new(token: String) -> Result<Self> {
        Self::with_endpoints(
            token,
            "https://api.themoviedb.org/3",
            "https://files.tmdb.org/p/exports",
        )
    }

    pub fn with_endpoints(token: String, endpoint: &str, exports: &str) -> Result<Self> {
        ensure!(
            !token.is_empty(),
            "TRAKKIN_MAPPINGS_SOURCE_TMDB_TOKEN is required"
        );
        Ok(Self {
            http: Http::new(Duration::from_millis(20))?,
            token,
            endpoint: endpoint.into(),
            exports: exports.into(),
        })
    }

    fn download_export(&self, name: &str, started: i64) -> Result<NamedTempFile> {
        let date = DateTime::from_timestamp(started, 0)
            .context("Invalid export timestamp")?
            .date_naive()
            - TimeDelta::days(1);
        let filename = format!("{name}_{}.json.gz", date.format("%m_%d_%Y"));
        self.http
            .gzip_export(
                &format!("GET /{name}_{{date}}.json.gz"),
                self.http.client.get(format!("{}/{filename}", self.exports)),
            )
            .with_context(|| format!("Read TMDB export {filename}"))
    }

    fn fetch_record(&self, key: &str) -> Result<Option<Value>> {
        let (_, record_id) = DEFINITION.key_parts(key)?;
        let record = self.http.json_optional(
            "GET /movie/{id}",
            self.http
                .client
                .get(format!("{}/movie/{record_id}", self.endpoint))
                .bearer_auth(&self.token)
                .query(&[(
                    "append_to_response",
                    "external_ids,alternative_titles,translations",
                )]),
        )?;
        if let Some(record) = &record {
            ensure!(
                id(record, "id")?.to_string() == record_id,
                "TMDB returned a different record"
            );
        }
        Ok(record)
    }

    fn acquire_task(&self, request: &AcquisitionRequest) -> Result<Acquired> {
        let key = &request.task.key;
        Ok(Acquired {
            records: vec![Snapshot {
                key: key.clone(),
                value: self.fetch_record(key)?,
                descriptor: TaskDescriptor::default(),
            }],
            ..Acquired::default()
        })
    }

    fn changes(&self, watermark: i64, cursor: &Value, until: i64) -> Result<Page> {
        let ChangesCursor {
            mut page,
            start,
            end,
        } = if cursor.is_null() {
            ChangesCursor::first(watermark)
        } else {
            serde_json::from_value(cursor.clone()).context("Invalid TMDB change cursor")?
        };
        ensure!(
            (1..=MAX_CHANGE_PAGES).contains(&page),
            "Invalid TMDB change page"
        );
        let start_date = DateTime::from_timestamp(start, 0)
            .context("Invalid TMDB start timestamp")?
            .date_naive();
        let until_date = DateTime::from_timestamp(until, 0)
            .context("Invalid TMDB end timestamp")?
            .date_naive();
        let mut end_date = DateTime::from_timestamp(end.unwrap_or(until), 0)
            .context("Invalid TMDB window end timestamp")?
            .date_naive()
            .min(start_date + TimeDelta::days(12))
            .min(until_date);
        ensure!(start_date <= end_date, "TMDB watermark is in the future");
        let (result, total) = loop {
            let request = self
                .http
                .client
                .get(format!("{}/movie/changes", self.endpoint))
                .bearer_auth(&self.token)
                .query(&[
                    ("page", page.to_string()),
                    ("start_date", start_date.to_string()),
                    ("end_date", end_date.to_string()),
                ]);
            let result = self.http.json("GET /movie/changes", request)?;
            let total = result["total_pages"]
                .as_u64()
                .context("Missing TMDB total_pages")?;
            if total <= MAX_CHANGE_PAGES || start_date == end_date {
                break (result, total);
            }
            end_date = start_date + TimeDelta::days((end_date - start_date).num_days() / 2);
            page = 1;
        };
        ensure!(
            total <= MAX_CHANGE_PAGES,
            "TMDB lists more than {MAX_CHANGE_PAGES} change pages for {start_date}"
        );
        let end = end_date.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp();
        let changes = array(&result, "results")?
            .iter()
            .map(|record| Ok(Discovered::fetch(format!("movie:{}", id(record, "id")?))))
            .collect::<Result<_>>()?;
        let next = if page < total {
            Some(ChangesCursor {
                page: page + 1,
                start,
                end: Some(end),
            })
        } else {
            (end_date < until_date).then(|| ChangesCursor::first(end + 86_400))
        };
        Ok(Page {
            changes,
            next: next.map(serde_json::to_value).transpose()?,
            ..Page::default()
        })
    }
}

impl Source for Tmdb {
    fn record_domain<'a>(&self, key: &'a str) -> Option<&'a str> {
        DEFINITION.key_parts(key).ok().map(|(domain, _)| domain)
    }

    fn request_counter(&self) -> Option<RequestCounter> {
        Some(self.http.requests.clone())
    }

    fn is_fatal_error(&self, error: &anyhow::Error) -> bool {
        http::is_fatal(error)
    }

    fn acquisition(&self) -> Option<Acquisition<'_>> {
        Some(Acquisition::new(
            16,
            |task| self.acquire_task(task),
            http::is_fatal,
        ))
    }

    fn source(&self) -> &'static str {
        Self::NAMESPACE
    }

    fn resume(&self, _mode: Mode) -> Resume {
        Resume::Cursor
    }

    fn required_catalogue_domains(&self) -> Vec<&str> {
        Self::DOMAINS.to_vec()
    }

    fn discover(
        &mut self,
        mode: Mode,
        watermark: Option<i64>,
        cursor: &Value,
        until: i64,
    ) -> Result<Page> {
        ensure!(
            mode == Mode::Incremental,
            "TMDB bootstrap requires a durable inventory"
        );
        self.changes(watermark.context("Missing TMDB watermark")?, cursor, until)
    }

    fn inventory_discovery(&mut self) -> Option<&mut dyn InventoryDiscovery> {
        Some(self)
    }

    fn fetch(&mut self, requests: &[FetchRequest]) -> Result<Vec<Option<Value>>> {
        parallel_map(requests, 16, |request| self.fetch_record(&request.key))
    }
}

#[cfg(test)]
mod tests;
