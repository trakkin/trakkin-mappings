mod orders;
mod projection;

use std::{collections::BTreeSet, time::Duration};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use trakkin_mappings_source::{
    Acquired, Acquisition, AcquisitionRequest, Discovered, FetchRequest, Mode, ObservedRecord,
    Page, RequestCounter, Resume, Snapshot, Source, TaskDescriptor, TaskRequest,
    http::{self, Http, array, id},
    parallel_map,
    registry::{Attribution, Catalogue, Scope, SourceDefinition, numeric_key, required_env},
};

use self::orders::Part;

pub const DEFINITION: SourceDefinition = SourceDefinition {
    namespace: Tvdb::NAMESPACE,
    icon_url: Some("https://cdn.jsdelivr.net/gh/homarr-labs/dashboard-icons/svg/tvdb.svg"),
    attribution: Some(Attribution {
        name: "TheTVDB",
        url: "https://thetvdb.com",
        note: "Metadata provided by TheTVDB.",
    }),
    domains: Tvdb::DOMAINS,
    catalogues: &[Tvdb::MOVIES, Tvdb::TELEVISION],
    open: |catalogue| {
        Ok(Box::new(Tvdb::new(
            required_env("TRAKKIN_MAPPINGS_SOURCE_TVDB_API_KEY")?,
            std::env::var("TRAKKIN_MAPPINGS_SOURCE_TVDB_PIN").ok(),
            catalogue,
        )?))
    },
    record_key: numeric_key,
    projection: &projection::NativeProjection,
    projection_id: "video",
    projection_revision: 1,
};

pub struct Tvdb {
    http: Http,
    token: String,
    endpoint: String,
    domains: Scope,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CatalogueCursor {
    kind: usize,
    page: u64,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(tag = "stage", rename_all = "snake_case", deny_unknown_fields)]
enum TaskStage {
    #[default]
    Record,
    CatalogueSeason {
        record: String,
    },
    Order {
        series: u64,
        order: String,
        page: u64,
    },
}

impl Tvdb {
    pub(crate) const NAMESPACE: &str = "com.thetvdb";
    pub const DOMAINS: &[&str] = &["movie", "series", "season", "episode"];
    pub const MOVIES: Catalogue = Catalogue::new("movie", &["movie"]);
    pub const TELEVISION: Catalogue = Catalogue::new("series", &["series", "season", "episode"]);

    pub fn new(api_key: String, pin: Option<String>, catalogue: Catalogue) -> Result<Self> {
        Self::with_endpoint(api_key, pin, catalogue, "https://api4.thetvdb.com/v4")
    }

    pub fn with_endpoint(
        api_key: String,
        pin: Option<String>,
        catalogue: Catalogue,
        endpoint: &str,
    ) -> Result<Self> {
        Self::build(
            api_key,
            pin,
            Scope::owned(&DEFINITION, catalogue)?,
            endpoint,
        )
    }

    #[cfg(test)]
    pub(crate) fn with_fixture_endpoint(
        api_key: String,
        pin: Option<String>,
        selected: &[&str],
        endpoint: &str,
    ) -> Result<Self> {
        Self::build(
            api_key,
            pin,
            Scope::fixture(&DEFINITION, selected)?,
            endpoint,
        )
    }

    fn build(api_key: String, pin: Option<String>, domains: Scope, endpoint: &str) -> Result<Self> {
        ensure!(
            !api_key.is_empty(),
            "TRAKKIN_MAPPINGS_SOURCE_TVDB_API_KEY is required"
        );
        let http = Http::new(Duration::ZERO)?;
        let mut body = json!({"apikey":api_key});
        if let Some(pin) = pin.filter(|pin| !pin.is_empty()) {
            body["pin"] = json!(pin);
        }
        let result = http.json(
            "POST /login",
            http.client.post(format!("{endpoint}/login")).json(&body),
        )?;
        let token = result["data"]["token"]
            .as_str()
            .context("Missing TVDB login token")?
            .to_owned();
        Ok(Self {
            http,
            token,
            endpoint: endpoint.into(),
            domains,
        })
    }

    fn get(&self, route: &str, path: &str, params: &[(&str, String)]) -> Result<Value> {
        let result = self.http.json(
            route,
            self.http
                .client
                .get(format!("{}{path}", self.endpoint))
                .bearer_auth(&self.token)
                .query(params),
        )?;
        ensure!(
            result["status"] == "success",
            "TVDB response was not successful"
        );
        Ok(result)
    }

    fn catalogue(&mut self, cursor: &Value) -> Result<Page> {
        let first = Self::DOMAINS
            .iter()
            .position(|domain| self.domains.contains(domain))
            .unwrap();
        let CatalogueCursor { kind, page } = if cursor.is_null() {
            CatalogueCursor {
                kind: first,
                page: 0,
            }
        } else {
            serde_json::from_value(cursor.clone()).context("Invalid TVDB catalogue cursor")?
        };
        let (media_type, prefix) = match kind {
            0 => ("movies", "movie"),
            1 => ("series", "series"),
            2 => ("seasons", "season"),
            3 => ("episodes", "episode"),
            _ => anyhow::bail!("Invalid TVDB catalogue cursor"),
        };
        ensure!(
            self.domains.contains(prefix),
            "TVDB catalogue cursor belongs to another domain"
        );
        let result = self.get(
            &format!("GET /{media_type}"),
            &format!("/{media_type}"),
            &[("page", page.to_string())],
        )?;
        let mut changes = Vec::new();
        for record in array(&result, "data")? {
            let key = format!("{prefix}:{}", id(record, "id")?);
            let mut descriptor = TaskDescriptor::default();
            if prefix == "season" && complete_season_base(record) {
                descriptor.stage = Some(json!(TaskStage::CatalogueSeason {
                    record: serde_json::to_string(record)?,
                }));
            }
            changes.push(Discovered::acquire(key, descriptor));
        }
        let next = next_page(&result, page)?
            .map(|page| CatalogueCursor { kind, page })
            .or_else(|| {
                Self::DOMAINS
                    .iter()
                    .enumerate()
                    .skip(kind + 1)
                    .find(|(_, domain)| self.domains.contains(domain))
                    .map(|(kind, _)| CatalogueCursor { kind, page: 0 })
            });
        Ok(Page {
            changes,
            next: next.map(serde_json::to_value).transpose()?,
            ..Page::default()
        })
    }

    fn fetch_record(&self, key: &str) -> Result<Option<Value>> {
        let (kind, record_id) = key.split_once(':').context("Invalid TVDB key")?;
        let path = match kind {
            "movie" => "movies",
            "series" => "series",
            "season" => "seasons",
            "episode" => "episodes",
            _ => anyhow::bail!("Invalid TVDB record type"),
        };
        let record_id: u64 = record_id.parse()?;
        let detail = if kind == "season" { "" } else { "/extended" };
        let mut request = self
            .http
            .client
            .get(format!("{}/{path}/{record_id}{detail}", self.endpoint))
            .bearer_auth(&self.token);
        if matches!(kind, "movie" | "series") {
            request = request.query(&[("short", true)]);
        }
        let Some(result) = self
            .http
            .json_optional(&format!("GET /{path}/{{id}}{detail}"), request)?
        else {
            return Ok(None);
        };
        ensure!(
            result["status"] == "success",
            "TVDB fetch was not successful"
        );
        let record = result.get("data").context("Missing TVDB record data")?;
        ensure!(
            id(record, "id")? == record_id,
            "TVDB returned a different record"
        );
        Ok(Some(record.clone()))
    }

    fn acquire_order_page(&self, series: u64, order: &str, page: u64) -> Result<Acquired> {
        let mut acquired = Acquired::default();
        let result = self.get(
            "GET /series/{id}/episodes/{order}",
            &format!("/series/{series}/episodes/{order}"),
            &[("page", page.to_string())],
        )?;
        ensure!(
            id(&result["data"]["series"], "id")? == series,
            "TVDB order belongs to another series"
        );
        let episodes = array(&result["data"], "episodes")?;
        for episode in episodes {
            ensure!(
                id(episode, "seriesId")? == series,
                "TVDB ordered episode belongs to another series"
            );
        }
        acquired.part = Some(json!(Part::Order {
            order: order.to_owned(),
            page,
            episodes: episodes.clone(),
        }));
        if let Some(next) = next_page(&result, page)? {
            acquired.tasks.push(order_task(series, order, next));
        }
        Ok(acquired)
    }

    fn acquire_task(&self, request: &AcquisitionRequest) -> Result<Acquired> {
        let task = &request.task;
        let stage = task
            .descriptor
            .stage
            .as_ref()
            .map(TaskStage::deserialize)
            .transpose()
            .context("Invalid TVDB task stage")?
            .unwrap_or_default();
        let mut acquired = Acquired::default();
        if let TaskStage::Order {
            series,
            order,
            page,
        } = &stage
        {
            return self.acquire_order_page(*series, order, *page);
        }
        let catalogue_record = match &stage {
            TaskStage::CatalogueSeason { record } => Some(
                serde_json::from_str::<Value>(record)
                    .context("Decode cached TVDB catalogue record")?,
            ),
            _ => None,
        };
        let record = if task.descriptor.deletion.is_some() {
            None
        } else if task.key.starts_with("season:")
            && let Some(record) = catalogue_record.as_ref()
            && complete_season_base(record)
            && task.key == format!("season:{}", id(record, "id")?)
        {
            Some(record.clone())
        } else {
            self.fetch_record(&task.key)?
        };
        let mut descriptor = task.descriptor.clone();
        if matches!(
            task.key.split_once(':').map(|(kind, _)| kind),
            Some("season" | "episode")
        ) && let Some(record) = &record
        {
            descriptor.parent = record["seriesId"]
                .as_u64()
                .filter(|&id| id > 0)
                .map(|id| format!("series:{id}"));
        }
        if task.key.starts_with("series:")
            && let Some(record) = record
        {
            let series = id(&record, "id")?;
            for order in orders::names(&record)? {
                acquired.tasks.push(order_task(series, order, 0));
            }
            acquired.part = Some(json!(Part::Series { record }));
        } else if task
            .key
            .split_once(':')
            .is_some_and(|(kind, _)| self.domains.contains(kind))
        {
            acquired.records.push(Snapshot {
                key: task.key.clone(),
                value: record,
                descriptor,
            });
        }
        Ok(acquired)
    }
}

impl Source for Tvdb {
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
            12,
            |task| self.acquire_task(task),
            http::is_fatal,
        ))
    }

    fn assemble(
        &self,
        root: &str,
        pieces: &[Acquired],
        _retained: &mut BTreeSet<String>,
    ) -> Result<Vec<Snapshot>> {
        orders::assemble(root, pieces)
    }

    fn required_catalogue_domains(&self) -> Vec<&str> {
        self.domains.iter().collect()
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

    fn discover(
        &mut self,
        _mode: Mode,
        _watermark: Option<i64>,
        cursor: &Value,
        _until: i64,
    ) -> Result<Page> {
        self.catalogue(cursor)
    }

    fn fetch(&mut self, requests: &[FetchRequest]) -> Result<Vec<Option<ObservedRecord>>> {
        parallel_map(requests, 12, |request| {
            Ok(self.fetch_record(&request.key)?.map(Into::into))
        })
    }
}

fn next_page(result: &Value, page: u64) -> Result<Option<u64>> {
    let next = result
        .get("links")
        .and_then(|links| links.get("next"))
        .context("Missing TVDB pagination links")?;
    if next.is_null() || next.as_str() == Some("") {
        return Ok(None);
    }
    let link = next.as_str().context("Invalid TVDB next link")?;
    let base = reqwest::Url::parse("https://api4.thetvdb.com/v4/")?;
    let url = base.join(link)?;
    let next = url
        .query_pairs()
        .find(|(key, _)| key == "page")
        .context("Missing TVDB next page")?
        .1
        .parse::<u64>()?;
    ensure!(next > page, "TVDB pagination did not advance");
    Ok(Some(next))
}

fn complete_season_base(record: &Value) -> bool {
    id(record, "id").is_ok()
        && id(record, "seriesId").is_ok()
        && record["number"].as_u64().is_some()
        && id(&record["type"], "id").is_ok()
        && record["type"]["type"]
            .as_str()
            .is_some_and(|kind| !kind.is_empty())
}

fn order_task(series: u64, order: &str, page: u64) -> TaskRequest {
    TaskRequest {
        key: format!("@order:{series}:{order}:{page:020}"),
        descriptor: TaskDescriptor {
            stage: Some(json!(TaskStage::Order {
                series,
                order: order.into(),
                page,
            })),
            ..TaskDescriptor::default()
        },
    }
}

#[cfg(test)]
mod tests;
