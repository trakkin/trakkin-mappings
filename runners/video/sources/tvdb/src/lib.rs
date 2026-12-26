mod acquisition;
mod inventory;
mod orders;
mod projection;

use std::{collections::BTreeSet, time::Duration};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use trakkin_mappings_source::{
    Acquired, Acquisition, Discovered, FetchRequest, Mode, ObservedRecord, Page, RequestCounter,
    Resume, Snapshot, Source, TaskDescriptor, WorkRequest,
    http::{self, Http, id},
    parallel_map,
    registry::{Attribution, Catalogue, Scope, SourceDefinition, numeric_key, required_env},
    storage::Record,
};

pub const DEFINITION: SourceDefinition = SourceDefinition {
    namespace: Tvdb::NAMESPACE,
    icon_url: Some("https://cdn.jsdelivr.net/gh/homarr-labs/dashboard-icons/svg/tvdb.svg"),
    attribution: Some(Attribution {
        name: "TheTVDB",
        url: "https://thetvdb.com",
        note: "Metadata provided by TheTVDB.",
    }),
    coordination_key: None,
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

const UPDATE_OVERLAP: i64 = 3600;

pub struct Tvdb {
    http: Http,
    token: String,
    endpoint: String,
    domains: Scope,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(tag = "stage", rename_all = "snake_case", deny_unknown_fields)]
enum TaskStage {
    #[default]
    Record,
    CatalogueChild,
    CatalogueSeason {
        record: String,
    },
    Update {
        fingerprint: String,
        deletion: Option<Deletion>,
    },
    Order {
        series: u64,
        order: String,
        page: u64,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Deletion {
    record: Value,
    parent: Option<String>,
}

impl Tvdb {
    pub(crate) const NAMESPACE: &str = "com.thetvdb";
    pub const DOMAINS: &[&str] = &["movie", "series", "season", "episode"];
    pub const MOVIES: Catalogue = Catalogue::new("movie", &["movie"]);
    pub const TELEVISION: Catalogue = Catalogue::new("series", &["series", "season", "episode"]);

    fn observe_episode(&self, key: &str) -> bool {
        key.starts_with("episode:")
            && self.domains.contains("episode")
            && self.domains.contains("series")
    }

    fn single_domain(&self) -> Option<&str> {
        let mut domains = self.domains.iter();
        (domains.len() == 1).then(|| domains.next().unwrap())
    }

    pub fn new(api_key: String, pin: Option<String>, catalogue: Catalogue) -> Result<Self> {
        Self::build(
            api_key,
            pin,
            Scope::owned(&DEFINITION, catalogue)?,
            "https://api4.thetvdb.com/v4",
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

    fn max_incremental_age(&self) -> Option<i64> {
        Some(90 * 86400 - UPDATE_OVERLAP - 300)
    }

    fn verification_domains(&self) -> Vec<&str> {
        if self.domains.contains("series") {
            vec!["series"]
        } else {
            Vec::new()
        }
    }

    fn parent_domain(&self, key: &str) -> Option<&str> {
        (self.domains.contains("series")
            && (key.starts_with("season:") || key.starts_with("episode:")))
        .then_some("series")
    }

    fn defer_parent(&self, discovery: &Discovered, mode: Mode) -> bool {
        match mode {
            Mode::Incremental => self.observe_episode(discovery.key()),
            Mode::Full => discovery.task().is_some_and(catalogue_child),
        }
    }

    fn related_work(
        &self,
        piece: &Acquired,
        current_parent: &mut dyn FnMut(&str) -> Result<Option<std::sync::Arc<Record>>>,
    ) -> Result<Vec<WorkRequest>> {
        let mut work = Vec::new();
        for request in &piece.related {
            let child = piece.records.iter().find(|snapshot| {
                catalogue_child(&snapshot.descriptor)
                    && snapshot.descriptor.parent.as_ref() == Some(&request.root)
                    && request
                        .descriptor
                        .requirements
                        .affected
                        .contains(&snapshot.key)
            });
            if request.descriptor.trigger.parent_move.is_none()
                && request.descriptor.requirements.affected.len() == 1
                && let Some(child) = child
                && let Some(payload) = child.value.as_ref()
                && let Some(parent) = current_parent(&request.root)?
                && orders::covers_catalogue_child(&child.key, payload, &parent.payload)
            {
                continue;
            }
            work.push(request.clone());
        }
        Ok(work)
    }

    fn acquisition(&self) -> Option<Acquisition<'_>> {
        Some(Acquisition::new(
            12,
            |task| self.acquire_task(task),
            http::is_fatal,
        ))
    }

    fn assemble(&self, root: &str, pieces: &[Acquired]) -> Result<Vec<Snapshot>> {
        orders::assemble(root, pieces, &mut |_| Ok(None))
    }

    fn assemble_with_saved(
        &self,
        root: &str,
        pieces: &[Acquired],
        saved: &mut dyn FnMut(&str) -> Result<Option<Record>>,
        _retained: &mut BTreeSet<String>,
    ) -> Result<Vec<Snapshot>> {
        orders::assemble(root, pieces, saved)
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
        mode: Mode,
        watermark: Option<i64>,
        cursor: &Value,
        _until: i64,
    ) -> Result<Page> {
        if mode == Mode::Incremental {
            return self.changes(watermark.context("Missing TVDB watermark")?, cursor);
        }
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

fn catalogue_child(task: &TaskDescriptor) -> bool {
    matches!(
        task.stage
            .as_ref()
            .and_then(|value| value["stage"].as_str()),
        Some("catalogue_child" | "catalogue_season")
    )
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

#[cfg(test)]
mod tests;
