use serde_json::Map;
use trakkin_mappings_source::{AcquisitionRequest, TaskDescriptor, TaskRequest};

use crate::{
    assembly::Part,
    episode_groups::{GroupInventory, confirms_group_owner},
    *,
};

#[derive(Default, Deserialize, Serialize)]
#[serde(tag = "stage", rename_all = "snake_case", deny_unknown_fields)]
enum TaskStage {
    #[default]
    Record,
    Season {
        show: u64,
        number: u64,
        id: u64,
    },
    Episode {
        show: u64,
        season: u64,
        number: u64,
        season_id: u64,
        id: u64,
        listed_parent_matches: bool,
    },
    UnlistedGroup,
}

impl TaskStage {
    fn decode(task: &TaskRequest) -> Result<Self> {
        Ok(task
            .descriptor
            .stage
            .as_ref()
            .map(Self::deserialize)
            .transpose()
            .context("Invalid TMDB task stage")?
            .unwrap_or_default())
    }
}

impl Tmdb {
    pub(super) fn membership_scope_for(
        &self,
        task: &TaskRequest,
    ) -> Result<Option<Map<String, Value>>> {
        let lists_groups = matches!(TaskStage::decode(task)?, TaskStage::Record)
            && task.key.starts_with("tv:")
            && self.domains.contains("episode_group");
        Ok(lists_groups.then(|| Map::from_iter([("domain".into(), json!("episode_group"))])))
    }

    pub(super) fn acquire_task(&self, request: &AcquisitionRequest) -> Result<Acquired> {
        let task = &request.task;
        let stage = TaskStage::decode(task)?;
        let mut acquired = Acquired::default();
        if task.descriptor.observation.deletion.is_some() {
            acquired.records.push(Snapshot {
                key: task.key.clone(),
                value: None,
                descriptor: task.descriptor.clone(),
            });
            return Ok(acquired);
        }
        let root = request.root.as_str();
        if let TaskStage::UnlistedGroup = stage {
            return self.acquire_unlisted_group(task, root);
        }
        if task.key.starts_with("tv:") {
            let show: u64 = task.key[3..].parse()?;
            let mut append = vec!["external_ids", "alternative_titles", "translations"];
            if self.domains.contains("episode_group") {
                append.push("episode_groups");
            }
            let mut record = self.http.json_optional(
                "GET /tv/{id}",
                self.http
                    .client
                    .get(format!("{}/tv/{show}", self.endpoint))
                    .bearer_auth(&self.token)
                    .query(&[("append_to_response", append.join(","))]),
            )?;
            if let Some(record) = &mut record {
                ensure!(
                    id(record, "id")? == show,
                    "TMDB returned a different record"
                );
                crate::prune_payload(record);
            }
            acquired.reconcile = self.hierarchy();
            if self.domains.contains("episode_group") {
                let groups = record
                    .as_ref()
                    .map(|record| GroupInventory::read(show, record))
                    .transpose()?
                    .unwrap_or_default();
                let (listed, unlisted) = groups.plan(request)?;
                acquired.tasks.extend(
                    listed
                        .into_iter()
                        .map(|key| (key, None))
                        .chain(
                            unlisted
                                .into_iter()
                                .map(|key| (key, Some(json!(TaskStage::UnlistedGroup)))),
                        )
                        .map(|(key, stage)| TaskRequest {
                            key,
                            descriptor: TaskDescriptor {
                                parent: Some(root.into()),
                                stage,
                                ..TaskDescriptor::default()
                            },
                        }),
                );
            }
            if let Some(record) = &record
                && (self.domains.contains("season") || self.domains.contains("episode"))
            {
                for season in array(record, "seasons")? {
                    acquired.tasks.push(season_task(root, show, season)?);
                }
            }
            if self.domains.contains("tv") {
                acquired.records.push(Snapshot {
                    key: task.key.clone(),
                    value: record,
                    descriptor: TaskDescriptor::default(),
                });
            }
            return Ok(acquired);
        }
        let metadata = &task.descriptor.metadata;
        let saved_address = metadata.get("address").and_then(Value::as_str);
        let address = match stage {
            TaskStage::Season { show, number, .. } => format!("season:{show}/{number}"),
            TaskStage::Episode {
                show,
                season,
                number,
                ..
            } => format!("episode:{show}/{season}/{number}"),
            TaskStage::Record => saved_address.unwrap_or(&task.key).to_owned(),
            _ => anyhow::bail!("Invalid TMDB task kind"),
        };
        let record = fetch_address(&self.http, &self.token, &self.endpoint, &address)?;
        let mut key = task.key.clone();
        if let TaskStage::Season {
            show,
            number: season,
            id: expected,
        } = stage
            && let Some(season_record) = record.as_ref()
        {
            ensure!(
                season_record["id"].as_u64() == Some(expected),
                "TMDB season identity changed during acquisition"
            );
            if self.domains.contains("episode") {
                for episode in array(season_record, "episodes")? {
                    acquired.tasks.push(
                        episode_task(root, show, season, expected, episode).with_context(|| {
                            format!("Invalid TMDB episode listing in {address}")
                        })?,
                    );
                }
            }
            acquired.part = Some(json!(Part::Season { id: expected }));
        } else if let TaskStage::Episode {
            id: listed,
            season_id,
            number,
            listed_parent_matches,
            ..
        } = stage
        {
            ensure!(
                listed_parent_matches
                    || record.as_ref().and_then(|record| record["id"].as_u64()) == Some(listed),
                "TMDB episode {listed} at {address} belongs to another season or show"
            );
            key = match &record {
                Some(record) => format!("episode:{}", id(record, "id")?),
                None => format!("episode:{listed}"),
            };
            acquired.part = Some(json!(Part::Episode {
                season_id,
                number,
                key: key.clone(),
            }));
        } else if address != task.key
            && let Some(record) = &record
        {
            let expected: u64 = task
                .key
                .split_once(':')
                .context("Invalid TMDB key")?
                .1
                .parse()?;
            ensure!(
                id(record, "id")? == expected,
                "TMDB address {address} for {} now belongs to another entity",
                task.key
            );
        }
        if key
            .split_once(':')
            .is_some_and(|(kind, _)| self.domains.contains(kind))
            || matches!(stage, TaskStage::Season { .. })
        {
            let mut descriptor = TaskDescriptor {
                parent: task.descriptor.parent.clone(),
                ..TaskDescriptor::default()
            };
            if let Some(season_id) = match stage {
                TaskStage::Episode { season_id, .. } => Some(season_id),
                _ => metadata.get("season_id").and_then(Value::as_u64),
            } {
                descriptor
                    .metadata
                    .insert("season_id".into(), Value::from(season_id));
            }
            if matches!(stage, TaskStage::Season { .. } | TaskStage::Episode { .. })
                || saved_address.is_some()
            {
                descriptor
                    .metadata
                    .insert("address".into(), Value::String(address));
            }
            acquired.records.push(Snapshot {
                key,
                value: record,
                descriptor,
            });
        }
        Ok(acquired)
    }

    fn acquire_unlisted_group(&self, task: &TaskRequest, root: &str) -> Result<Acquired> {
        let mut acquired = Acquired::default();
        let show = root
            .strip_prefix("tv:")
            .and_then(|id| id.parse::<u64>().ok())
            .filter(|id| *id > 0)
            .context("Invalid TMDB episode group parent")?;
        ensure!(
            task.key.starts_with("episode_group:")
                && task.descriptor.parent.as_deref() == Some(root)
                && self.domains.contains("episode_group"),
            "Invalid TMDB episode group removal check"
        );
        if let Some(record) = fetch_address(&self.http, &self.token, &self.endpoint, &task.key)? {
            if confirms_group_owner(&record, show) {
                acquired.records.push(Snapshot {
                    key: task.key.clone(),
                    value: Some(record),
                    descriptor: TaskDescriptor {
                        parent: Some(root.into()),
                        binding: trakkin_mappings_source::ParentBinding {
                            require_current_parent: true,
                            ..Default::default()
                        },
                        ..TaskDescriptor::default()
                    },
                });
            } else {
                acquired.retained.insert(task.key.clone());
            }
        } else {
            acquired.records.push(Snapshot {
                key: task.key.clone(),
                value: None,
                descriptor: TaskDescriptor {
                    parent: Some(root.into()),
                    observation: trakkin_mappings_source::TaskObservation {
                        deletion: Some(json!({"reason":"not_found"})),
                        ..Default::default()
                    },
                    ..TaskDescriptor::default()
                },
            });
        }
        Ok(acquired)
    }
}

fn season_task(root: &str, show: u64, season: &Value) -> Result<TaskRequest> {
    let id = id(season, "id")?;
    Ok(TaskRequest {
        key: format!("season:{id}"),
        descriptor: TaskDescriptor {
            parent: Some(root.into()),
            stage: Some(json!(TaskStage::Season {
                show,
                number: season["season_number"]
                    .as_u64()
                    .context("Missing TMDB season number")?,
                id,
            })),
            ..TaskDescriptor::default()
        },
    })
}

fn episode_task(
    root: &str,
    show: u64,
    season: u64,
    season_id: u64,
    episode: &Value,
) -> Result<TaskRequest> {
    let number = episode["episode_number"]
        .as_u64()
        .context("Invalid TMDB episode number")?;
    Ok(TaskRequest {
        key: format!("@episode:{show}:{season}:{number}"),
        descriptor: TaskDescriptor {
            parent: Some(root.into()),
            stage: Some(json!(TaskStage::Episode {
                show,
                season,
                number,
                season_id,
                id: id(episode, "id")?,
                listed_parent_matches: episode["season_number"].as_u64() == Some(season)
                    && episode["show_id"].as_u64() == Some(show),
            })),
            ..TaskDescriptor::default()
        },
    })
}
