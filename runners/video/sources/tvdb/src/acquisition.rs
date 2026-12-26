use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use trakkin_mappings_source::{
    Acquired, AcquisitionIntent, AcquisitionRequest, Snapshot, TaskDescriptor, TaskRequest,
    WorkRequest,
    http::{array, id},
};

use crate::{
    TaskStage, Tvdb, complete_season_base, next_page,
    orders::{Part, SeriesOrders, episode_membership},
};

impl Tvdb {
    pub(super) fn fetch_record(&self, key: &str) -> Result<Option<Value>> {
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

    pub(super) fn acquire_task(&self, request: &AcquisitionRequest) -> Result<Acquired> {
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
                    acquired.related.push(WorkRequest {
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
