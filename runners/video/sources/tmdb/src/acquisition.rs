use chrono::NaiveDate;
use serde_json::Map;
use trakkin_mappings_source::{
    AcquisitionIntent, AcquisitionRequest, TaskDescriptor, TaskRequest, WorkRequest,
};

use crate::{
    assembly::Part,
    episode_batch::{EPISODES_PER_BATCH, EpisodeRoute},
    episode_groups::{GroupChanges, GroupInventory, confirms_group_owner},
    season_refresh::{
        EPISODE_LISTING, EpisodeListing, SEASON_COUNTS, SeasonCounts, SeasonPlan,
        complete_external_ids,
    },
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
        partial: bool,
    },
    Episode {
        show: u64,
        season: u64,
        number: u64,
        season_id: u64,
        id: u64,
        partial: bool,
        listed_parent_matches: bool,
    },
    EpisodeBatch {
        show: u64,
        season: u64,
        season_id: u64,
        #[serde(default)]
        partial: bool,
        routes: Vec<EpisodeRoute>,
    },
    UnlistedGroup,
    ChangedEpisode {
        show: u64,
        seasons: Vec<SeasonRoute>,
        #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
        scheduled_seasons: BTreeSet<u64>,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SeasonRoute {
    id: u64,
    number: u64,
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
enum EpisodeChange {
    Metadata,
    Membership,
}

enum Refresh {
    Full,
    None,
    Selected {
        seasons: BTreeSet<u64>,
        episodes: BTreeMap<u64, EpisodeChange>,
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
    pub(super) fn episode_record_key(task: &TaskRequest) -> Option<String> {
        match TaskStage::decode(task).ok()? {
            TaskStage::Episode {
                id, partial: true, ..
            } => Some(format!("episode:{id}")),
            _ => None,
        }
    }

    pub(super) fn membership_scope_for(
        &self,
        task: &TaskRequest,
    ) -> Result<Option<Map<String, Value>>> {
        Ok(match TaskStage::decode(task)? {
            TaskStage::Season {
                id, partial: true, ..
            } => Some(Map::from_iter([("season_id".into(), Value::from(id))])),
            TaskStage::Record
                if task.key.starts_with("tv:") && self.domains.contains("episode_group") =>
            {
                Some(Map::from_iter([("domain".into(), json!("episode_group"))]))
            }
            _ => None,
        })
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
        if let TaskStage::EpisodeBatch {
            show,
            season,
            season_id,
            partial,
            routes,
        } = &stage
        {
            return self.acquire_episode_batch(root, *show, *season, *season_id, *partial, routes);
        }
        if let TaskStage::ChangedEpisode {
            show,
            seasons,
            scheduled_seasons,
        } = &stage
        {
            return self.acquire_changed_episode(request, *show, seasons, scheduled_seasons);
        }
        if task.key.starts_with("tv:") {
            let show: u64 = task.key[3..].parse()?;
            let windows = if self.hierarchy() && !task.descriptor.requires_full() {
                change_windows(&task.descriptor)
            } else {
                Vec::new()
            };
            let window = windows.first();
            let mut append = vec!["external_ids", "alternative_titles", "translations"];
            if window.is_some() {
                append.push("changes");
            }
            if self.domains.contains("episode_group") {
                append.push("episode_groups");
            }
            let mut upstream = self
                .http
                .client
                .get(format!("{}/tv/{show}", self.endpoint))
                .bearer_auth(&self.token)
                .query(&[("append_to_response", append.join(","))]);
            if let Some((start, end)) = window {
                upstream = upstream.query(&[("start_date", start), ("end_date", end)]);
            }
            let mut record = self.http.json_optional("GET /tv/{id}", upstream)?;
            if let Some(record) = &mut record {
                ensure!(
                    id(record, "id")? == show,
                    "TMDB returned a different record"
                );
                crate::prune_payload(record);
            }
            let hierarchy = if self.hierarchy() {
                record.as_ref().map(hierarchy_signature).transpose()?
            } else {
                None
            };
            let groups = if self.domains.contains("episode_group") {
                Some(
                    record
                        .as_ref()
                        .map(|record| GroupInventory::read(show, record))
                        .transpose()?
                        .unwrap_or_default(),
                )
            } else {
                None
            };
            let partial = !self.domains.contains("episode") || self.domains.contains("season");
            let season_counts = if self.hierarchy() {
                record.as_ref().and_then(SeasonCounts::read)
            } else {
                None
            };
            let stored_hash = request
                .stored
                .as_ref()
                .and_then(|stored| stored["hierarchy"].as_str())
                .or_else(|| {
                    task.descriptor
                        .metadata
                        .get("hierarchy")
                        .and_then(Value::as_str)
                });
            let grown = if hierarchy
                .as_deref()
                .is_some_and(|hash| stored_hash == Some(hash))
            {
                Some(BTreeSet::new())
            } else {
                season_counts
                    .as_ref()
                    .zip(request.stored.as_ref())
                    .and_then(|(counts, stored)| counts.grown_seasons(stored))
            };
            let mut group_changes = GroupChanges::default();
            let mut plan = record.as_ref().map_or(Refresh::Full, |record| {
                refresh_plan(
                    record,
                    request,
                    window.is_some() && partial && grown.is_some(),
                    &mut group_changes,
                )
            });
            if let Some(record) = &record {
                for (start, end) in windows.iter().skip(1) {
                    if matches!(plan, Refresh::Full) {
                        break;
                    }
                    let history = self.http.json_optional(
                        "GET /tv/{id}/changes",
                        self.http
                            .client
                            .get(format!("{}/tv/{show}/changes", self.endpoint))
                            .bearer_auth(&self.token)
                            .query(&[("start_date", start), ("end_date", end)]),
                    )?;
                    let next = history.as_ref().map_or(Refresh::Full, |history| {
                        plan_changes(record, history, &mut group_changes)
                    });
                    plan = plan.merged(next);
                }
            }
            if (matches!(plan, Refresh::Selected { .. })
                && !(self.domains.contains("season") && self.domains.contains("episode")))
                || grown.as_ref().is_some_and(|grown| !grown.is_empty()
                    && !matches!(&plan, Refresh::Selected { seasons, .. } if grown.is_subset(seasons)))
            {
                plan = Refresh::Full;
            }
            acquired.reconcile = self.hierarchy() && matches!(plan, Refresh::Full);
            if let Some(groups) = &groups {
                let (listed, unlisted) =
                    groups.plan(request, &group_changes, matches!(plan, Refresh::Full))?;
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
            if let Some(record) = &record {
                if !matches!(plan, Refresh::Full) {
                    acquired.part = Some(json!(Part::ScopedShow));
                }
                if self.domains.contains("season") || self.domains.contains("episode") {
                    match &plan {
                        Refresh::Full => {
                            for season in array(record, "seasons")? {
                                acquired.tasks.push(season_task(
                                    show,
                                    &season_route(season)?,
                                    root,
                                    false,
                                ));
                            }
                        }
                        Refresh::Selected { seasons, episodes } => {
                            for season in array(record, "seasons")?.iter().filter(|season| {
                                seasons.contains(&season["id"].as_u64().unwrap_or(0))
                            }) {
                                let route = season_route(season)?;
                                let mut season_work = season_task(show, &route, root, true);
                                season_work
                                    .descriptor
                                    .requirements
                                    .windows
                                    .clone_from(&task.descriptor.requirements.windows);
                                season_work
                                    .descriptor
                                    .requirements
                                    .affected
                                    .extend(episodes.keys().map(|id| format!("episode:{id}")));
                                if grown
                                    .as_ref()
                                    .is_some_and(|grown| grown.contains(&route.id))
                                    && let Some(count) = season["episode_count"].as_u64()
                                {
                                    season_work
                                        .descriptor
                                        .metadata
                                        .insert("expected_episode_count".into(), json!(count));
                                }
                                acquired.tasks.push(season_work);
                            }
                            if !episodes.is_empty() {
                                let stage = json!(TaskStage::ChangedEpisode {
                                    show,
                                    seasons: array(record, "seasons")?
                                        .iter()
                                        .map(season_route)
                                        .collect::<Result<_>>()?,
                                    scheduled_seasons: seasons.clone(),
                                });
                                for (episode, change) in episodes {
                                    let mut descriptor = TaskDescriptor {
                                        parent: Some(root.into()),
                                        stage: Some(stage.clone()),
                                        ..TaskDescriptor::default()
                                    };
                                    descriptor.require(match change {
                                        EpisodeChange::Metadata => AcquisitionIntent::Metadata,
                                        EpisodeChange::Membership => AcquisitionIntent::Membership,
                                    });
                                    acquired.tasks.push(TaskRequest {
                                        key: format!("episode:{episode}"),
                                        descriptor,
                                    });
                                }
                            }
                        }
                        Refresh::None => {}
                    }
                }
            }
            if let Some(record) = record.as_mut().and_then(Value::as_object_mut) {
                record.remove("changes");
            }
            if self.domains.contains("tv") {
                acquired.records.push(Snapshot {
                    key: task.key.clone(),
                    value: record,
                    descriptor: TaskDescriptor {
                        metadata: [
                            ("hierarchy", hierarchy.map(Value::from)),
                            (
                                SEASON_COUNTS,
                                season_counts.as_ref().map(|counts| json!(counts)),
                            ),
                            (
                                "group_signatures",
                                groups.as_ref().map(|groups| json!(groups)),
                            ),
                        ]
                        .into_iter()
                        .filter_map(|(key, value)| Some((key.into(), value?)))
                        .collect(),
                        ..TaskDescriptor::default()
                    },
                });
            }
            return Ok(acquired);
        }
        let metadata = &task.descriptor.metadata;
        let saved_address = metadata.get("address").and_then(Value::as_str);
        let (address, partial) = match stage {
            TaskStage::Season {
                show,
                number,
                partial,
                ..
            } => (format!("season:{show}/{number}"), partial),
            TaskStage::Episode {
                show,
                season,
                number,
                partial,
                ..
            } => (format!("episode:{show}/{season}/{number}"), partial),
            TaskStage::Record => (saved_address.unwrap_or(&task.key).to_owned(), false),
            _ => anyhow::bail!("Invalid TMDB task kind"),
        };
        if let TaskStage::Episode {
            season_id,
            partial: true,
            ..
        } = stage
            && request.stored.as_ref().is_some_and(|stored| {
                stored["parent"]
                    .as_str()
                    .is_some_and(|parent| parent != root)
                    || stored["season_id"]
                        .as_u64()
                        .is_some_and(|id| id != season_id)
            })
        {
            require_parent(&mut acquired, root, &task.key);
            return Ok(acquired);
        }
        let record = fetch_address(&self.http, &self.token, &self.endpoint, &address);
        if partial
            && match &record {
                Ok(found) => found.is_none(),
                Err(error) => crate::identity_mismatch(error),
            }
        {
            require_parent(&mut acquired, root, &task.key);
            return Ok(acquired);
        }
        let record = record?;
        let mut key = task.key.clone();
        if let TaskStage::Season {
            show,
            number: season,
            id: expected,
            ..
        } = stage
            && let Some(season_record) = record.as_ref()
        {
            if season_record["id"].as_u64() != Some(expected) {
                if partial {
                    require_parent(&mut acquired, root, &task.key);
                    return Ok(acquired);
                }
                return Err(OutdatedListing(format!(
                    "TMDB season {expected} is no longer at {address}"
                ))
                .into());
            }
            let episodes = array(season_record, "episodes")?;
            if partial {
                let current: BTreeSet<_> = episodes
                    .iter()
                    .map(|episode| Ok(format!("episode:{}", id(episode, "id")?)))
                    .collect::<Result<_>>()?;
                if request
                    .members
                    .as_ref()
                    .is_none_or(|members| members.iter().any(|member| !current.contains(member)))
                    || metadata
                        .get("expected_episode_count")
                        .is_some_and(|count| count.as_u64() != Some(episodes.len() as u64))
                {
                    require_parent(&mut acquired, root, &task.key);
                    return Ok(acquired);
                }
            }
            let mut reused = BTreeSet::new();
            if self.domains.contains("episode") {
                let windows = if partial {
                    change_windows(&task.descriptor)
                } else {
                    Vec::new()
                };
                if !windows.is_empty()
                    && request
                        .stored
                        .as_ref()
                        .is_some_and(|stored| stored[EPISODE_LISTING].is_object())
                    && let Some(listing) = EpisodeListing::read(show, season, episodes)?
                {
                    match self.season_plan(request, &address, expected, listing, &windows)? {
                        SeasonPlan::All => {}
                        SeasonPlan::ReconcileShow => {
                            require_parent(&mut acquired, root, &task.key);
                            return Ok(acquired);
                        }
                        SeasonPlan::Selective(keys) => reused = keys,
                    }
                }
                acquired.tasks.extend(
                    episode_tasks(
                        root,
                        show,
                        season,
                        expected,
                        request.members.as_deref().filter(|_| partial),
                        episodes,
                        &reused,
                    )
                    .with_context(|| format!("Invalid TMDB episode listing in {address}"))?,
                );
            }
            acquired.part = Some(json!(Part::Season {
                id: expected,
                members: request.members.clone(),
                reused,
            }));
        } else if let TaskStage::Episode {
            id: listed,
            show,
            season_id,
            number,
            listed_parent_matches,
            ..
        } = stage
        {
            key = format!("episode:{listed}");
            if partial
                && record.as_ref().is_some_and(|record| {
                    record["id"].as_u64() != Some(listed)
                        || (!record["show_id"].is_null()
                            && record["show_id"].as_u64() != Some(show))
                })
            {
                require_parent(&mut acquired, root, &task.key);
                return Ok(acquired);
            }
            if !listed_parent_matches
                && record.as_ref().and_then(|record| record["id"].as_u64()) != Some(listed)
            {
                if partial {
                    require_parent(&mut acquired, root, &task.key);
                    return Ok(acquired);
                }
                return Err(OutdatedListing(format!(
                    "TMDB episode {listed} at {address} belongs to another season or show"
                ))
                .into());
            }
            if let Some(record) = &record {
                if task
                    .descriptor
                    .requirements
                    .intents
                    .contains(&AcquisitionIntent::ExternalIdentifiers)
                {
                    ensure!(
                        complete_external_ids(record),
                        "Incomplete TMDB episode external IDs at {address}"
                    );
                }
                key = format!("episode:{}", id(record, "id")?);
            }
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

    fn acquire_episode_batch(
        &self,
        root: &str,
        show: u64,
        season: u64,
        season_id: u64,
        partial: bool,
        routes: &[EpisodeRoute],
    ) -> Result<Acquired> {
        ensure!(
            root == format!("tv:{show}") && self.domains.contains("episode"),
            "Invalid TMDB episode batch parent or domain"
        );
        let mut records = self.fetch_episode_batch(show, season, season_id, routes)?;
        let mut acquired = Acquired::default();
        let mut episodes = Vec::new();
        for &route in routes {
            let number = route.number;
            if let Some(record) = records.remove(&number) {
                let key = format!("episode:{}", route.id);
                episodes.push((number, key.clone()));
                acquired.records.push(Snapshot {
                    key,
                    value: Some(record),
                    descriptor: TaskDescriptor {
                        parent: Some(root.into()),
                        metadata: Map::from_iter([
                            (
                                "address".into(),
                                json!(format!("episode:{show}/{season}/{number}")),
                            ),
                            ("season_id".into(), json!(season_id)),
                        ]),
                        ..TaskDescriptor::default()
                    },
                });
            } else {
                let mut task = episode_task(root, show, season, season_id, partial, route, true);
                if partial {
                    task.descriptor
                        .require(AcquisitionIntent::ExternalIdentifiers);
                }
                acquired.tasks.push(task);
            }
        }
        if !episodes.is_empty() {
            acquired.part = Some(json!(Part::EpisodeBatch {
                season_id,
                episodes
            }));
        }
        Ok(acquired)
    }

    fn acquire_changed_episode(
        &self,
        request: &AcquisitionRequest,
        show: u64,
        seasons: &[SeasonRoute],
        scheduled_seasons: &BTreeSet<u64>,
    ) -> Result<Acquired> {
        let root = &request.root;
        let key = &request.task.key;
        ensure!(
            *root == format!("tv:{show}") && show > 0,
            "Invalid TMDB changed episode parent"
        );
        let expected: u64 = key
            .strip_prefix("episode:")
            .context("Invalid TMDB changed episode key")?
            .parse()?;
        ensure!(
            expected > 0 && *key == format!("episode:{expected}"),
            "Invalid TMDB changed episode ID"
        );

        let mut acquired = Acquired::default();
        let route = request.stored.as_ref().and_then(|stored| {
            if stored["parent"].as_str() != Some(root.as_str()) {
                return None;
            }
            let season_id = stored["season_id"].as_u64()?;
            let season = seasons.iter().find(|season| season.id == season_id)?;
            let number = stored["address"]
                .as_str()?
                .strip_prefix(&format!("episode:{show}/{}/", season.number))?;
            let parsed: u64 = number.parse().ok()?;
            (number == parsed.to_string()).then_some((season, parsed))
        });
        let Some((season, number)) = route else {
            require_parent(&mut acquired, root, key);
            return Ok(acquired);
        };
        if scheduled_seasons.contains(&season.id) {
            return Ok(acquired);
        }

        let descriptor = &request.task.descriptor;
        let intents = &descriptor.requirements.intents;
        if !intents.contains(&AcquisitionIntent::Metadata)
            || intents.contains(&AcquisitionIntent::Membership)
            || descriptor.requires_full()
        {
            acquired.tasks.push(season_task(show, season, root, true));
            return Ok(acquired);
        }

        let address = format!("episode:{show}/{}/{number}", season.number);
        let record = match fetch_address(&self.http, &self.token, &self.endpoint, &address) {
            Err(error) if crate::identity_mismatch(&error) => None,
            result => result?,
        };
        let Some(record) = record.filter(|record| {
            record["id"].as_u64() == Some(expected)
                && (record["show_id"].is_null() || record["show_id"].as_u64() == Some(show))
        }) else {
            require_parent(&mut acquired, root, key);
            return Ok(acquired);
        };
        ensure!(
            complete_external_ids(&record),
            "Missing or incomplete TMDB episode external IDs"
        );
        acquired.part = Some(json!(Part::VerifiedEpisode {
            season_id: season.id,
        }));
        acquired.records.push(Snapshot {
            key: key.clone(),
            value: Some(record),
            descriptor: TaskDescriptor {
                parent: Some(root.clone()),
                metadata: Map::from_iter([
                    ("address".into(), Value::from(address)),
                    ("season_id".into(), Value::from(season.id)),
                ]),
                ..TaskDescriptor::default()
            },
        });
        Ok(acquired)
    }
}

fn require_parent(acquired: &mut Acquired, root: &str, reason: &str) {
    let mut descriptor = TaskDescriptor {
        trigger: trakkin_mappings_source::TaskTrigger {
            parent_move: Some(format!("tmdb:{root}:{reason}")),
            ..Default::default()
        },
        ..TaskDescriptor::default()
    };
    descriptor.require(AcquisitionIntent::Full);
    acquired.related.push(WorkRequest {
        root: root.into(),
        descriptor,
    });
}

fn season_route(season: &Value) -> Result<SeasonRoute> {
    Ok(SeasonRoute {
        id: id(season, "id")?,
        number: season["season_number"]
            .as_u64()
            .context("Missing TMDB season number")?,
    })
}

fn season_task(show: u64, season: &SeasonRoute, root: &str, partial: bool) -> TaskRequest {
    TaskRequest {
        key: format!("season:{}", season.id),
        descriptor: TaskDescriptor {
            parent: Some(root.into()),
            stage: Some(json!(TaskStage::Season {
                show,
                number: season.number,
                id: season.id,
                partial,
            })),
            ..TaskDescriptor::default()
        },
    }
}

fn episode_tasks(
    root: &str,
    show: u64,
    season: u64,
    season_id: u64,
    partial_members: Option<&[String]>,
    listing: &[Value],
    reused: &BTreeSet<u64>,
) -> Result<Vec<TaskRequest>> {
    let partial = partial_members.is_some();
    let members: BTreeSet<_> = partial_members
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect();
    let single = |route, listed| {
        let mut task = episode_task(root, show, season, season_id, partial, route, listed);
        if !reused.is_empty() {
            task.descriptor
                .require(AcquisitionIntent::ExternalIdentifiers);
        }
        task
    };
    let mut ids = BTreeSet::new();
    let mut numbers = BTreeSet::new();
    let mut valid = true;
    let mut candidates = Vec::new();
    for episode in listing {
        let id = id(episode, "id")?;
        let number = episode["episode_number"]
            .as_u64()
            .context("Invalid TMDB episode number")?;
        let listed = episode["season_number"].as_u64() == Some(season)
            && episode["show_id"].as_u64() == Some(show);
        valid &= listed && ids.insert(id) && numbers.insert(number);
        if !reused.contains(&id) {
            candidates.push((EpisodeRoute { number, id }, listed));
        }
    }
    let mut standalone = Vec::new();
    let mut routes = Vec::new();
    for (route, listed) in candidates {
        if valid
            && (!partial
                || (!reused.is_empty()
                    && members.contains(format!("episode:{}", route.id).as_str())))
        {
            routes.push(route);
        } else {
            standalone.push(single(route, listed));
        }
    }
    routes.sort_unstable_by_key(|route| route.number);
    standalone.extend(routes.chunks(EPISODES_PER_BATCH).map(|chunk| {
        let first = chunk[0];
        if chunk.len() == 1 {
            return single(first, true);
        }
        TaskRequest {
            key: format!("@episode-batch:{show}:{season}:{}", first.number),
            descriptor: TaskDescriptor {
                parent: Some(root.into()),
                stage: Some(json!(TaskStage::EpisodeBatch {
                    show,
                    season,
                    season_id,
                    partial,
                    routes: chunk.to_vec(),
                })),
                ..TaskDescriptor::default()
            },
        }
    }));
    Ok(standalone)
}

fn episode_task(
    root: &str,
    show: u64,
    season: u64,
    season_id: u64,
    partial: bool,
    route: EpisodeRoute,
    listed_parent_matches: bool,
) -> TaskRequest {
    let EpisodeRoute { number, id } = route;
    TaskRequest {
        key: format!("@episode:{show}:{season}:{number}"),
        descriptor: TaskDescriptor {
            parent: Some(root.into()),
            stage: Some(json!(TaskStage::Episode {
                show,
                season,
                number,
                season_id,
                id,
                partial,
                listed_parent_matches,
            })),
            ..TaskDescriptor::default()
        },
    }
}

fn hierarchy_signature(record: &Value) -> Result<String> {
    let mut seasons = array(record, "seasons")?
        .iter()
        .map(|season| {
            Ok((
                id(season, "id")?,
                season["season_number"]
                    .as_u64()
                    .context("Missing TMDB season number")?,
                season["episode_count"].clone(),
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    seasons.sort_by_key(|(id, number, _)| (*number, *id));
    trakkin_mappings_source::content_hash(
        &json!({"seasons":seasons.into_iter().map(|(id,season_number,episode_count)| json!({"id":id,"season_number":season_number,"episode_count":episode_count})).collect::<Vec<_>>(),"number_of_seasons":record["number_of_seasons"],"number_of_episodes":record["number_of_episodes"]}),
    )
}

fn refresh_plan(
    record: &Value,
    request: &AcquisitionRequest,
    can_select: bool,
    group_changes: &mut GroupChanges,
) -> Refresh {
    if request.stored.is_none() || request.task.descriptor.requires_full() || !can_select {
        return Refresh::Full;
    }
    plan_changes(record, &record["changes"], group_changes)
}

fn plan_changes(record: &Value, history: &Value, group_changes: &mut GroupChanges) -> Refresh {
    if history["total_pages"]
        .as_u64()
        .is_some_and(|pages| pages > 1)
    {
        return Refresh::Full;
    }
    let Some(changes) = history["changes"].as_array() else {
        return Refresh::Full;
    };
    if changes.is_empty() {
        let Some(seasons) = record["seasons"].as_array().and_then(|seasons| {
            seasons
                .iter()
                .map(|season| season["id"].as_u64().filter(|id| *id > 0))
                .collect::<Option<BTreeSet<_>>>()
        }) else {
            return Refresh::Full;
        };
        return if seasons.is_empty() {
            Refresh::None
        } else {
            Refresh::Selected {
                seasons,
                episodes: BTreeMap::new(),
            }
        };
    }
    let mut seasons = BTreeSet::new();
    let mut episodes = BTreeMap::<u64, EpisodeChange>::new();
    for change in changes {
        let Some(key) = change["key"].as_str() else {
            return Refresh::Full;
        };
        if metadata_key(key) {
            continue;
        }
        if matches!(key, "episode_groups" | "episode_group") {
            group_changes.observe(key, change);
            continue;
        }
        let field = match key {
            "season" => "season_id",
            "episode" => "episode_id",
            _ => return Refresh::Full,
        };
        let Some(items) = change["items"].as_array().filter(|items| !items.is_empty()) else {
            return Refresh::Full;
        };
        for item in items {
            let ids: BTreeSet<_> = ["value", "original_value"]
                .iter()
                .filter_map(|value| item[*value][field].as_u64().filter(|id| *id > 0))
                .collect();
            if ids.is_empty() {
                return Refresh::Full;
            }
            if key == "season" {
                seasons.extend(ids);
                continue;
            }
            let route_changed = ["episode_number", "season_number", "series_id", "show_id"]
                .iter()
                .any(
                    |field| match (item["original_value"].get(field), item["value"].get(field)) {
                        (Some(before), Some(after)) => before != after,
                        _ => false,
                    },
                );
            let change = if ids.len() > 1
                || item["value"][field].as_u64().is_none()
                || item["action"]
                    .as_str()
                    .is_some_and(|action| action != "updated")
                || route_changed
            {
                EpisodeChange::Membership
            } else {
                EpisodeChange::Metadata
            };
            for id in ids {
                episodes
                    .entry(id)
                    .and_modify(|current| *current = (*current).max(change))
                    .or_insert(change);
            }
        }
    }
    if seasons.iter().any(|id| {
        !record["seasons"].as_array().is_some_and(|known| {
            known
                .iter()
                .any(|season| season["id"].as_u64() == Some(*id))
        })
    }) {
        return Refresh::Full;
    }
    if seasons.is_empty() && episodes.is_empty() {
        Refresh::None
    } else {
        Refresh::Selected { seasons, episodes }
    }
}

impl Refresh {
    fn merged(self, next: Self) -> Self {
        match (self, next) {
            (Self::Full, _) | (_, Self::Full) => Self::Full,
            (Self::None, plan) | (plan, Self::None) => plan,
            (
                Self::Selected {
                    mut seasons,
                    mut episodes,
                },
                Self::Selected {
                    seasons: more_seasons,
                    episodes: more_episodes,
                },
            ) => {
                seasons.extend(more_seasons);
                for (id, change) in more_episodes {
                    episodes
                        .entry(id)
                        .and_modify(|current| *current = (*current).max(change))
                        .or_insert(change);
                }
                Self::Selected { seasons, episodes }
            }
        }
    }
}

fn change_windows(descriptor: &TaskDescriptor) -> Vec<(String, String)> {
    const MAX_SPAN_DAYS: i64 = 12;
    const MAX_WINDOWS: usize = 32;
    let Some(mut ranges) = descriptor
        .requirements
        .windows
        .iter()
        .copied()
        .map(|window| {
            let start = DateTime::from_timestamp(window.from?, 0)?.date_naive();
            let end = DateTime::from_timestamp(window.until, 0)?.date_naive();
            (end >= start && (end - start).num_days() <= MAX_SPAN_DAYS).then_some((start, end))
        })
        .collect::<Option<Vec<_>>>()
    else {
        return Vec::new();
    };
    ranges.sort_unstable();
    let mut merged: Vec<(NaiveDate, NaiveDate)> = Vec::new();
    for (start, end) in ranges {
        if let Some((left, right)) = merged.last_mut()
            && (start - *right).num_days() <= 1
            && (end.max(*right) - *left).num_days() <= MAX_SPAN_DAYS
        {
            *right = (*right).max(end);
        } else {
            merged.push((start, end));
        }
    }
    if merged.len() > MAX_WINDOWS {
        return Vec::new();
    }
    merged
        .into_iter()
        .map(|(start, end)| (start.to_string(), end.to_string()))
        .collect()
}

fn metadata_key(key: &str) -> bool {
    matches!(
        key,
        "adult"
            | "air_date"
            | "alternative_titles"
            | "also_known_as"
            | "backdrop_path"
            | "cast"
            | "certifications"
            | "character_names"
            | "created_by"
            | "crew"
            | "episode_run_time"
            | "external_ids"
            | "freebase_id"
            | "freebase_mid"
            | "general"
            | "genres"
            | "guest_stars"
            | "homepage"
            | "images"
            | "imdb_id"
            | "in_production"
            | "languages"
            | "name"
            | "network"
            | "networks"
            | "origin_country"
            | "original_language"
            | "original_name"
            | "overview"
            | "plot_keywords"
            | "popularity"
            | "poster_path"
            | "production_companies"
            | "production_countries"
            | "runtime"
            | "season_regular"
            | "spoken_languages"
            | "status"
            | "tagline"
            | "translations"
            | "tvdb_id"
            | "tvrage_id"
            | "type"
            | "videos"
            | "wikidata_id"
    )
}
