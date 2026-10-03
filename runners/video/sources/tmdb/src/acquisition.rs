use trakkin_mappings_source::{AcquisitionRequest, TaskDescriptor, TaskRequest};

use crate::*;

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
                && self.domains.contains("season")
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
        let saved_address = task
            .descriptor
            .metadata
            .get("address")
            .and_then(Value::as_str);
        let address = match stage {
            TaskStage::Season { show, number, .. } => format!("season:{show}/{number}"),
            TaskStage::Record => saved_address.unwrap_or(&task.key).to_owned(),
        };
        let record = fetch_address(&self.http, &self.token, &self.endpoint, &address)?;
        if let TaskStage::Season { id: expected, .. } = stage
            && let Some(season) = &record
        {
            ensure!(
                season["id"].as_u64() == Some(expected),
                "TMDB season identity changed during acquisition"
            );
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
        let mut descriptor = TaskDescriptor {
            parent: task.descriptor.parent.clone(),
            ..TaskDescriptor::default()
        };
        if matches!(stage, TaskStage::Season { .. }) || saved_address.is_some() {
            descriptor
                .metadata
                .insert("address".into(), Value::String(address));
        }
        acquired.records.push(Snapshot {
            key: task.key.clone(),
            value: record,
            descriptor,
        });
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
