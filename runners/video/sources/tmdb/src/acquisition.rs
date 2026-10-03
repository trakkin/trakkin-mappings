use trakkin_mappings_source::{AcquisitionRequest, TaskDescriptor, TaskRequest};

use crate::{assembly::Part, *};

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
    pub(super) fn acquire_task(&self, request: &AcquisitionRequest) -> Result<Acquired> {
        let task = &request.task;
        let stage = TaskStage::decode(task)?;
        let mut acquired = Acquired::default();
        if task.descriptor.deletion.is_some() {
            acquired.records.push(Snapshot {
                key: task.key.clone(),
                value: None,
                descriptor: task.descriptor.clone(),
            });
            return Ok(acquired);
        }
        let root = request.root.as_str();
        if task.key.starts_with("tv:") {
            let show: u64 = task.key[3..].parse()?;
            let mut record = self.http.json_optional(
                "GET /tv/{id}",
                self.http
                    .client
                    .get(format!("{}/tv/{show}", self.endpoint))
                    .bearer_auth(&self.token)
                    .query(&[(
                        "append_to_response",
                        "external_ids,alternative_titles,translations",
                    )]),
            )?;
            if let Some(record) = &mut record {
                ensure!(
                    id(record, "id")? == show,
                    "TMDB returned a different record"
                );
                crate::prune_payload(record);
            }
            acquired.reconcile = self.hierarchy();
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
