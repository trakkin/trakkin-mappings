mod acquisition;
mod assembly;
mod episode_batch;
mod episode_groups;
mod inventory;
mod projection;
mod season_refresh;

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, TimeDelta};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tempfile::NamedTempFile;
use trakkin_mappings_source::{
    Acquired, Acquisition, ChangeWindow, Discovered, FetchRequest, Mode, ObservedRecord, Page,
    RequestCounter, Resume, Snapshot, Source, TaskDescriptor,
    http::{self, Http, array, id},
    inventory::InventoryDiscovery,
    parallel_map,
    registry::{Attribution, Catalogue, Scope, SourceDefinition, numeric_key, required_env},
    storage::Record,
};

pub const DEFINITION: SourceDefinition = SourceDefinition {
    namespace: Tmdb::NAMESPACE,
    icon_url: Some("https://cdn.jsdelivr.net/gh/homarr-labs/dashboard-icons/svg/tmdb.svg"),
    attribution: Some(Attribution {
        name: "TMDB",
        url: "https://www.themoviedb.org",
        note: "This product uses the TMDB API but is not endorsed or certified by TMDB.",
    }),
    coordination_key: None,
    domains: Tmdb::DOMAINS,
    catalogues: &[Tmdb::MOVIES, Tmdb::TELEVISION],
    open: |catalogue| {
        Ok(Box::new(Tmdb::new(
            required_env("TRAKKIN_MAPPINGS_SOURCE_TMDB_TOKEN")?,
            catalogue,
        )?))
    },
    record_key: |kind, id| {
        if kind != "episode_group" {
            return numeric_key(kind, id);
        }
        ensure!(
            !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric()),
            "invalid TMDB episode group ID"
        );
        Ok(format!("{kind}:{id}"))
    },
    projection: &projection::NativeProjection,
    projection_id: "video",
    projection_revision: 1,
};

const MAX_CHANGE_PAGES: u64 = 500;
const EXPORTS: [(&str, &str); 4] = [
    ("movie", "movie_ids"),
    ("tv", "tv_series_ids"),
    ("movie", "adult_movie_ids"),
    ("tv", "adult_tv_series_ids"),
];

pub struct Tmdb {
    http: Http,
    token: String,
    endpoint: String,
    exports: String,
    domains: Scope,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ChangesCursor {
    kind: usize,
    page: u64,
    start: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<i64>,
}

#[derive(Debug)]
struct IdentityMismatch(&'static str);

#[derive(Debug)]
struct OutdatedListing(String);

impl ChangesCursor {
    fn first(kind: usize, start: i64) -> Self {
        Self {
            kind,
            page: 1,
            start,
            end: None,
        }
    }
}

impl Tmdb {
    pub(crate) const NAMESPACE: &str = "org.themoviedb";
    pub const DOMAINS: &[&str] = &["movie", "tv", "season", "episode", "episode_group"];
    pub const MOVIES: Catalogue = Catalogue::new("movie", &["movie"]);
    pub const TELEVISION: Catalogue =
        Catalogue::new("tv", &["tv", "season", "episode", "episode_group"]);

    fn crosses_catalogues(&self) -> bool {
        #[cfg(test)]
        if self.domains.catalogue().is_none() {
            return self.domains.contains("movie") && self.domains.contains("tv");
        }
        false
    }

    fn hierarchy(&self) -> bool {
        ["season", "episode", "episode_group"]
            .iter()
            .any(|domain| self.domains.contains(domain))
    }

    pub fn new(token: String, catalogue: Catalogue) -> Result<Self> {
        Self::with_endpoints(
            token,
            catalogue,
            "https://api.themoviedb.org/3",
            "https://files.tmdb.org/p/exports",
        )
    }

    pub fn with_endpoints(
        token: String,
        catalogue: Catalogue,
        endpoint: &str,
        exports: &str,
    ) -> Result<Self> {
        Self::build(
            token,
            Scope::owned(&DEFINITION, catalogue)?,
            endpoint,
            exports,
        )
    }

    #[cfg(test)]
    pub(crate) fn with_fixture_endpoints(
        token: String,
        selected: &[&str],
        endpoint: &str,
        exports: &str,
    ) -> Result<Self> {
        Self::build(
            token,
            Scope::fixture(&DEFINITION, selected)?,
            endpoint,
            exports,
        )
    }

    fn build(token: String, domains: Scope, endpoint: &str, exports: &str) -> Result<Self> {
        ensure!(
            !token.is_empty(),
            "TRAKKIN_MAPPINGS_SOURCE_TMDB_TOKEN is required"
        );
        Ok(Self {
            http: Http::new(Duration::from_millis(20))?,
            token,
            endpoint: endpoint.into(),
            exports: exports.into(),
            domains,
        })
    }

    fn download_export(&self, number: usize, started: i64) -> Result<NamedTempFile> {
        let date = DateTime::from_timestamp(started, 0)
            .context("Invalid export timestamp")?
            .date_naive()
            - TimeDelta::days(1);
        let filename = format!("{}_{}.json.gz", EXPORTS[number].1, date.format("%m_%d_%Y"));
        self.http
            .gzip_export(
                &format!("GET /{}_{{date}}.json.gz", EXPORTS[number].1),
                self.http.client.get(format!("{}/{filename}", self.exports)),
            )
            .with_context(|| format!("Read TMDB export {filename}"))
    }

    fn fetch_record(&self, request: &FetchRequest) -> Result<Option<Value>> {
        let key = request.key.as_str();
        let address = request.descriptor["address"].as_str().unwrap_or(key);
        let record = fetch_address(&self.http, &self.token, &self.endpoint, address)?;
        if address != key
            && let Some(record) = &record
        {
            let expected: u64 = key.split_once(':').context("Invalid TMDB key")?.1.parse()?;
            let actual = id(record, "id")?;
            ensure!(
                actual == expected,
                "TMDB address {address} for {key} now belongs to another entity (expected ID {expected}, received ID {actual})"
            );
        }
        Ok(record)
    }

    fn changes(&self, watermark: i64, cursor: &Value, until: i64) -> Result<Page> {
        let first = usize::from(!self.domains.contains("movie"));
        let ChangesCursor {
            kind,
            mut page,
            start,
            end,
        } = if cursor.is_null() {
            ChangesCursor::first(first, watermark)
        } else {
            serde_json::from_value(cursor.clone()).context("Invalid TMDB change cursor")?
        };
        ensure!(kind < 2, "Invalid TMDB change cursor");
        ensure!(
            (1..=MAX_CHANGE_PAGES).contains(&page),
            "Invalid TMDB change page"
        );
        ensure!(
            self.crosses_catalogues() || kind == first,
            "TMDB change cursor belongs to another domain"
        );
        let media_type = if kind == 0 { "movie" } else { "tv" };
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
                .get(format!("{}/{media_type}/changes", self.endpoint))
                .bearer_auth(&self.token)
                .query(&[
                    ("page", page.to_string()),
                    ("start_date", start_date.to_string()),
                    ("end_date", end_date.to_string()),
                ]);
            let result = self
                .http
                .json(&format!("GET /{media_type}/changes"), request)?;
            let total = result["total_pages"]
                .as_u64()
                .context("Missing TMDB total_pages")?;
            if total <= MAX_CHANGE_PAGES || start_date == end_date {
                break (result, total);
            }
            end_date = start_date + TimeDelta::days((end_date - start_date).num_days() / 2);
            page = 1;
        };
        let window = ChangeWindow {
            from: Some(
                start_date
                    .and_hms_opt(0, 0, 0)
                    .unwrap()
                    .and_utc()
                    .timestamp(),
            ),
            until: end_date.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp(),
        };
        let mut task = TaskDescriptor::default();
        task.requirements.windows.insert(window);
        let changes = array(&result, "results")?
            .iter()
            .map(|record| {
                Ok(Discovered::acquire(
                    format!("{media_type}:{}", id(record, "id")?),
                    task.clone(),
                ))
            })
            .collect::<Result<_>>()?;
        let truncated = page == MAX_CHANGE_PAGES && total > MAX_CHANGE_PAGES;
        let next = if page < total.min(MAX_CHANGE_PAGES) {
            Some(ChangesCursor {
                kind,
                page: page + 1,
                start,
                end: Some(window.until),
            })
        } else if end_date < until_date {
            Some(ChangesCursor::first(kind, window.until + 86_400))
        } else if kind == 0 && self.crosses_catalogues() {
            Some(ChangesCursor::first(1, watermark))
        } else {
            None
        };
        Ok(Page {
            changes,
            next: next.map(serde_json::to_value).transpose()?,
            feed_gap: truncated.then(|| {
                format!(
                    "Only {MAX_CHANGE_PAGES} of {total} change pages were available for {start_date}. Some records may be stale."
                )
            }),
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

    fn requires_root_restart(&self, error: &anyhow::Error) -> bool {
        error.is::<OutdatedListing>()
    }

    fn verification_domains(&self) -> Vec<&str> {
        let mut domains = Vec::new();
        if self.domains.contains("movie") {
            domains.push("movie");
        }
        if self.domains.contains("tv") || self.hierarchy() {
            domains.push("tv");
        }
        domains
    }

    fn acquisition(&self) -> Option<Acquisition<'_>> {
        Some(Acquisition::new(
            16,
            |task| self.acquire_task(task),
            http::is_fatal,
        ))
    }

    fn acquisition_record_key(
        &self,
        task: &trakkin_mappings_source::TaskRequest,
    ) -> Option<String> {
        Self::episode_record_key(task)
    }

    fn membership_scope(
        &self,
        task: &trakkin_mappings_source::TaskRequest,
    ) -> Result<Option<serde_json::Map<String, Value>>> {
        self.membership_scope_for(task)
    }

    fn assemble(&self, root: &str, pieces: &[Acquired]) -> Result<Vec<Snapshot>> {
        self.assemble_records(root, pieces, &mut |_| Ok(None), &mut BTreeSet::new())
    }

    fn assemble_with_saved(
        &self,
        root: &str,
        pieces: &[Acquired],
        saved: &mut dyn FnMut(&str) -> Result<Option<Record>>,
        retained: &mut BTreeSet<String>,
    ) -> Result<Vec<Snapshot>> {
        self.assemble_records(root, pieces, saved, retained)
    }

    fn replication_catalogue(&self) -> Option<Catalogue> {
        self.domains.catalogue()
    }

    fn source(&self) -> &'static str {
        Self::NAMESPACE
    }

    fn resume(&self, _mode: Mode) -> Resume {
        Resume::Cursor
    }

    fn absence(&self, key: String) -> Discovered {
        if matches!(
            key.split_once(':').map(|(domain, _)| domain),
            Some("movie" | "tv" | "episode_group")
        ) {
            Discovered::confirm_absent(key, false)
        } else {
            Discovered::absent(key, json!({"reason":"catalogue_absent"}))
        }
    }

    fn required_catalogue_domains(&self) -> Vec<&str> {
        self.domains
            .iter()
            .filter(|domain| matches!(*domain, "movie" | "tv"))
            .collect()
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

    fn reconcile_inventory_due(&self, watermark: i64, until: i64) -> bool {
        self.inventory_domains().next().is_some()
            && watermark.div_euclid(86_400) < until.div_euclid(86_400)
    }

    fn inventory_discovery(&mut self) -> Option<&mut dyn InventoryDiscovery> {
        Some(self)
    }

    fn fetch(&mut self, requests: &[FetchRequest]) -> Result<Vec<Option<ObservedRecord>>> {
        parallel_map(requests, 16, |request| {
            Ok(self.fetch_record(request)?.map(Into::into))
        })
    }
}

impl std::fmt::Display for IdentityMismatch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for IdentityMismatch {}

impl std::fmt::Display for OutdatedListing {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for OutdatedListing {}

fn identity_mismatch(error: &anyhow::Error) -> bool {
    error.is::<IdentityMismatch>()
}

fn fetch_address(http: &Http, token: &str, endpoint: &str, key: &str) -> Result<Option<Value>> {
    let (kind, record_id) = key.split_once(':').context("Invalid TMDB key")?;
    if kind == "episode_group" {
        ensure!(
            !record_id.is_empty() && record_id.bytes().all(|byte| byte.is_ascii_alphanumeric()),
            "Invalid TMDB episode group ID"
        );
        let Some(mut record) = http.json_optional(
            "GET /tv/episode_group/{id}",
            http.client
                .get(format!("{endpoint}/tv/episode_group/{record_id}"))
                .bearer_auth(token),
        )?
        else {
            return Ok(None);
        };
        ensure!(
            record["id"].as_str() == Some(record_id),
            "TMDB returned a different episode group"
        );
        array(&record, "groups")?;
        prune_payload(&mut record);
        return Ok(Some(record));
    }
    let parts = record_id
        .split('/')
        .map(str::parse::<u64>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let path = match (kind, parts.as_slice()) {
        ("movie" | "tv", [record_id]) if *record_id > 0 => format!("{kind}/{record_id}"),
        ("season", [show, season]) if *show > 0 => format!("tv/{show}/season/{season}"),
        ("episode", [show, season, episode]) if *show > 0 => {
            format!("tv/{show}/season/{season}/episode/{episode}")
        }
        _ => anyhow::bail!("Invalid TMDB record key"),
    };
    let append = if matches!(kind, "movie" | "tv") {
        "external_ids,alternative_titles,translations"
    } else {
        "external_ids"
    };
    let route = match kind {
        "movie" => "GET /movie/{id}",
        "tv" => "GET /tv/{id}",
        "season" => "GET /tv/{id}/season/{number}",
        _ => "GET /tv/{id}/season/{number}/episode/{number}",
    };
    let Some(mut record) = http.json_optional(
        route,
        http.client
            .get(format!("{endpoint}/{path}"))
            .bearer_auth(token)
            .query(&[("append_to_response", append)]),
    )?
    else {
        return Ok(None);
    };
    let native_id = id(&record, "id")
        .with_context(|| format!("Invalid TMDB record ID at {key} (id={})", record["id"]))?;
    match parts.as_slice() {
        [expected] => ensure!(native_id == *expected, "TMDB returned a different record"),
        [_, season] if record["season_number"].as_u64() != Some(*season) => {
            return Err(IdentityMismatch("TMDB returned a different season").into());
        }
        [_, season, episode]
            if record["season_number"].as_u64() != Some(*season)
                || record["episode_number"].as_u64() != Some(*episode) =>
        {
            return Err(IdentityMismatch("TMDB returned a different episode").into());
        }
        [_, _] | [_, _, _] => {}
        _ => unreachable!(),
    }
    prune_payload(&mut record);
    Ok(Some(record))
}

fn prune_payload(payload: &mut Value) {
    match payload {
        Value::Object(fields) => {
            fields.remove("crew");
            fields.remove("guest_stars");
            for value in fields.values_mut() {
                prune_payload(value);
            }
        }
        Value::Array(values) => {
            for value in values {
                prune_payload(value);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
