mod orders;
mod projection;

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use trakkin_mappings_source::{
    Acquired, Acquisition, AcquisitionIntent, AcquisitionRequest, Discovered, FetchRequest, Mode,
    ObservedRecord, Page, RequestCounter, Resume, Snapshot, Source, TaskDescriptor, TaskRequest,
    WorkRequest,
    http::{self, Http, array, id},
    parallel_map,
    registry::{Attribution, Catalogue, Scope, SourceDefinition, numeric_key, required_env},
    storage::Record,
};

use self::orders::{Part, SeriesOrders, episode_membership};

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

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CatalogueCursor {
    kind: usize,
    page: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdatesCursor {
    page: u64,
    since: i64,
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

struct UpdateEvent {
    deletion: Option<Value>,
    parent: Option<String>,
    hash: String,
    timestamp: Option<i64>,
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
            if matches!(prefix, "season" | "episode")
                && let Some(parent) = record["seriesId"].as_u64().filter(|id| *id > 0)
            {
                descriptor.parent = Some(format!("series:{parent}"));
            }
            if prefix == "season" && complete_season_base(record) {
                descriptor.stage = Some(json!(TaskStage::CatalogueSeason {
                    record: serde_json::to_string(record)?,
                }));
            } else if matches!(prefix, "season" | "episode") {
                descriptor.stage = Some(json!(TaskStage::CatalogueChild));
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
            drain_before_next: prefix == "series"
                && next.as_ref().is_some_and(|next| next.kind != kind),
            next: next.map(serde_json::to_value).transpose()?,
            ..Page::default()
        })
    }

    fn changes(&mut self, watermark: i64, cursor: &Value) -> Result<Page> {
        let mut repairs = Vec::new();
        let UpdatesCursor { page, since } = if cursor.is_null() {
            UpdatesCursor {
                page: 0,
                since: watermark.saturating_sub(UPDATE_OVERLAP),
            }
        } else {
            serde_json::from_value(cursor.clone()).context("Invalid TVDB update cursor")?
        };
        let mut params = vec![("since", since.to_string()), ("page", page.to_string())];
        if let Some(domain) = self.single_domain().filter(|domain| *domain != "series") {
            let kind = match domain {
                "movie" => "movies",
                "season" => "seasons",
                "episode" => "episodes",
                _ => unreachable!(),
            };
            params.push(("type", kind.into()));
        }
        let result = self.get("GET /updates", "/updates", &params)?;
        let mut events = BTreeMap::<String, Vec<UpdateEvent>>::new();
        let mut merges = BTreeSet::new();
        for update in array(&result, "data")? {
            if self.domains.contains("series")
                && (update["recordType"] == "seasontypes" || update["entityType"] == "seasontypes")
            {
                repairs.push(format!(
                    "season-types:{}",
                    trakkin_mappings_source::content_hash(update)?
                ));
                continue;
            }
            let Some(kind) = update["recordType"]
                .as_str()
                .and_then(record_kind)
                .or_else(|| update["entityType"].as_str().and_then(record_kind))
            else {
                continue;
            };
            let key = format!("{kind}:{}", id(update, "recordId")?);
            if !self.domains.contains(kind)
                && !(self.domains.contains("series") && matches!(kind, "season" | "episode"))
            {
                continue;
            }
            let hash = trakkin_mappings_source::content_hash(update)?;
            let parent = update["seriesId"]
                .as_u64()
                .filter(|id| *id > 0)
                .map(|parent| format!("series:{parent}"));
            let method = update["methodInt"]
                .as_u64()
                .context("Missing TVDB update method")?;
            ensure!((1..=3).contains(&method), "Unknown TVDB update method");
            let deletion = if method == 3 {
                if let Some(target) = update["mergeToId"].as_u64().filter(|target| *target > 0)
                    && let Some(kind) = record_kind(update["mergeToType"].as_str().unwrap_or(""))
                {
                    merges.insert(format!("{kind}:{target}"));
                }
                Some(update.clone())
            } else {
                None
            };
            events.entry(key).or_default().push(UpdateEvent {
                deletion,
                parent,
                hash,
                timestamp: update["timeStamp"].as_i64().filter(|stamp| *stamp >= 0),
            });
        }
        let mut changes = BTreeMap::new();
        for (key, events) in events {
            let descriptor = normalize_events(&events)?;
            changes.insert(key, descriptor);
        }
        for key in merges {
            changes.entry(key).or_default().parent = None;
        }
        let next = next_page(&result, page)?
            .map(|page| serde_json::to_value(UpdatesCursor { page, since }))
            .transpose()?;
        Ok(Page {
            changes: changes
                .into_iter()
                .map(|(key, task)| Discovered::acquire(key, task))
                .collect(),
            next,
            repairs,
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
            acquired.parents.push((
                format!("episode:{}", id(episode, "id")?),
                format!("series:{series}"),
            ));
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
        let (catalogue_record, fingerprint, deletion) = match &stage {
            TaskStage::Record | TaskStage::CatalogueChild => (None, "catalogue", None),
            TaskStage::CatalogueSeason { record } => (
                Some(
                    serde_json::from_str::<Value>(record)
                        .context("Decode cached TVDB catalogue record")?,
                ),
                "catalogue",
                None,
            ),
            TaskStage::Update {
                fingerprint,
                deletion,
            } => (None, fingerprint.as_str(), deletion.as_ref()),
            _ => anyhow::bail!("Invalid TVDB task kind"),
        };
        let record = if task.descriptor.observation.deletion.is_some() {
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
        let deferred_episode = !descriptor.requires_full() && self.observe_episode(&task.key);
        let membership = task
            .key
            .starts_with("episode:")
            .then(|| record.as_ref().and_then(episode_membership))
            .flatten();
        if let Some(signature) = &membership {
            descriptor
                .metadata
                .insert("episode_membership".into(), json!(signature));
        } else {
            descriptor.metadata.remove("episode_membership");
        }
        if record.is_none()
            && let Some(deletion) = deletion
        {
            descriptor.observation.deletion = Some(deletion.record.clone());
            if let Some(parent) = deletion.parent.as_deref() {
                if descriptor.parent.is_none() {
                    descriptor.parent = Some(parent.into());
                } else if descriptor.parent.as_deref() != Some(parent)
                    && self.domains.contains("series")
                {
                    acquired.related.push(trakkin_mappings_source::WorkRequest {
                        root: parent.into(),
                        descriptor: parent_requirement(
                            &task.key,
                            descriptor.observation.observed_at,
                            false,
                        ),
                    });
                }
            }
        }
        if matches!(
            task.key.split_once(':').map(|(kind, _)| kind),
            Some("season" | "episode")
        ) {
            if let Some(record) = &record {
                descriptor.parent = record["seriesId"]
                    .as_u64()
                    .filter(|&id| id > 0)
                    .map(|id| format!("series:{id}"));
            }
            if let Some(parent) = descriptor.parent.as_deref() {
                acquired.parents.push((task.key.clone(), parent.to_owned()));
                let unchanged_membership = deferred_episode
                    && membership.as_ref().is_some_and(|fingerprint| {
                        request.stored.as_ref().is_some_and(|stored| {
                            stored["parent"].as_str() == Some(parent)
                                && stored["episode_membership"].as_str() == Some(fingerprint)
                        })
                    });
                if self.domains.contains("series") && !unchanged_membership {
                    acquired.related.push(WorkRequest {
                        root: parent.into(),
                        descriptor: parent_requirement(
                            &task.key,
                            descriptor.observation.observed_at,
                            deferred_episode,
                        ),
                    });
                }
                if descriptor.metadata.get("parent_unresolved") == Some(&Value::Bool(true)) {
                    descriptor
                        .metadata
                        .insert("parent_unresolved".into(), Value::Bool(false));
                }
            } else if record.is_none() {
                descriptor
                    .metadata
                    .insert("parent_unresolved".into(), Value::Bool(true));
                eprintln!(
                    "Warning: TVDB deleted {} without identifying its parent series",
                    task.key
                );
            } else if self.domains.contains("series") {
                acquired.repair = Some(format!("unknown-parent:{}:{fingerprint}", task.key));
            }
        }
        if task.key.starts_with("series:")
            && let Some(record) = record
        {
            let series = id(&record, "id")?;
            if let Some(seasons) = record["seasons"].as_array() {
                for season in seasons {
                    acquired.parents.push((
                        format!("season:{}", id(season, "id")?),
                        format!("series:{series}"),
                    ));
                }
            }
            let orders = SeriesOrders::read(&record)?;
            let retained_orders = orders.reusable(&descriptor, request.stored.as_ref());
            for order in orders
                .names
                .iter()
                .filter(|order| !retained_orders.contains_key(*order))
            {
                acquired.tasks.push(order_task(series, order, 0));
            }
            acquired.part = Some(json!(Part::Series {
                record,
                retained_orders
            }));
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

fn normalize_events(events: &[UpdateEvent]) -> Result<TaskDescriptor> {
    let timestamp = events.iter().filter_map(|event| event.timestamp).max();
    let candidates: Vec<_> = events
        .iter()
        .filter(|event| event.timestamp.is_none() || event.timestamp == timestamp)
        .collect();
    let selected = candidates
        .iter()
        .max_by_key(|event| (event.timestamp, event.hash.as_str()))
        .context("Missing TVDB update event")?;
    let deleted = selected.deletion.is_some();
    let parent = selected.parent.as_deref();
    let ambiguous = candidates
        .iter()
        .any(|event| event.deletion.is_some() != deleted || event.parent.as_deref() != parent);
    let hashes: BTreeSet<_> = candidates.iter().map(|event| event.hash.as_str()).collect();
    let event = if hashes.len() == 1 {
        hashes.first().unwrap().to_string()
    } else {
        trakkin_mappings_source::content_hash(&json!(hashes))?
    };
    let (parent, deletion) = if ambiguous {
        (None, None)
    } else {
        let mut parent = selected.parent.clone();
        let deletion = selected.deletion.clone().map(|record| Deletion {
            record,
            parent: parent.take(),
        });
        (parent, deletion)
    };
    Ok(TaskDescriptor {
        parent,
        observation: trakkin_mappings_source::TaskObservation {
            observed_at: timestamp
                .filter(|_| !ambiguous && candidates.iter().all(|event| event.timestamp.is_some())),
            ..Default::default()
        },
        stage: Some(json!(TaskStage::Update {
            fingerprint: event,
            deletion,
        })),
        ..TaskDescriptor::default()
    })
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

fn parent_requirement(child: &str, observed_at: Option<i64>, order_only: bool) -> TaskDescriptor {
    let mut descriptor = TaskDescriptor {
        observation: trakkin_mappings_source::TaskObservation {
            observed_at,
            ..Default::default()
        },
        ..TaskDescriptor::default()
    };
    descriptor.require(if order_only {
        AcquisitionIntent::Ordering
    } else {
        AcquisitionIntent::Full
    });
    descriptor.requirements.affected.insert(child.into());
    descriptor
}

fn record_kind(kind: &str) -> Option<&'static str> {
    match kind {
        "movie" | "movies" => Some("movie"),
        "series" => Some("series"),
        "season" | "seasons" => Some("season"),
        "episode" | "episodes" => Some("episode"),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
