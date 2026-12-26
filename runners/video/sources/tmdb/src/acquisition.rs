use serde_json::Map;
use trakkin_mappings_source::{
    AcquisitionIntent, AcquisitionRequest, TaskDescriptor, TaskRequest, WorkRequest,
};

use crate::{
    assembly::Part,
    episode_batch::{EPISODES_PER_BATCH, EpisodeRoute},
    episode_groups::{GroupChanges, GroupInventory, confirms_group_owner},
    season_refresh::{
        SEASON_COUNTS, SeasonCounts, SeasonPlan, SeasonRoute, complete_external_ids,
        matches_episode,
    },
    series_refresh::{
        EpisodeChange, Refresh, change_windows, hierarchy_signature, plan_changes, refresh_plan,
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
        if task.descriptor.observation.deletion.is_some() {
            let mut acquired = Acquired::default();
            acquired.records.push(Snapshot {
                key: task.key.clone(),
                value: None,
                descriptor: task.descriptor.clone(),
            });
            return Ok(acquired);
        }
        let root = request.root.as_str();
        match stage {
            TaskStage::UnlistedGroup => self.acquire_unlisted_group(task, root),
            TaskStage::EpisodeBatch {
                show,
                season,
                season_id,
                partial,
                routes,
            } => self.acquire_episode_batch(root, show, season, season_id, partial, &routes),
            TaskStage::ChangedEpisode {
                show,
                seasons,
                scheduled_seasons,
            } => self.acquire_changed_episode(request, show, &seasons, &scheduled_seasons),
            TaskStage::Season {
                show,
                number,
                id,
                partial,
            } => self.acquire_season(request, show, SeasonRoute { id, number }, partial),
            TaskStage::Episode {
                show,
                season,
                number,
                season_id,
                id,
                partial,
                listed_parent_matches,
            } => self.acquire_episode(
                request,
                show,
                SeasonRoute {
                    id: season_id,
                    number: season,
                },
                EpisodeRoute { id, number },
                partial,
                listed_parent_matches,
            ),
            TaskStage::Record if let Some(show) = task.key.strip_prefix("tv:") => {
                self.acquire_show(request, show.parse()?)
            }
            TaskStage::Record => self.acquire_record(task),
        }
    }

    fn acquire_show(&self, request: &AcquisitionRequest, show: u64) -> Result<Acquired> {
        let task = &request.task;
        let root = request.root.as_str();
        let mut acquired = Acquired::default();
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
                        for season in array(record, "seasons")?
                            .iter()
                            .filter(|season| seasons.contains(&season["id"].as_u64().unwrap_or(0)))
                        {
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
        Ok(acquired)
    }

    fn acquire_record(&self, task: &TaskRequest) -> Result<Acquired> {
        let metadata = &task.descriptor.metadata;
        let address = metadata.get("address").and_then(Value::as_str);
        let value = self.fetch_record(&task.key, address)?;
        let mut acquired = Acquired::default();
        if task
            .key
            .split_once(':')
            .is_some_and(|(kind, _)| self.domains.contains(kind))
        {
            acquired.records.push(Snapshot {
                key: task.key.clone(),
                value,
                descriptor: record_descriptor(
                    task.descriptor.parent.clone(),
                    address.map(str::to_owned),
                    metadata.get("season_id").and_then(Value::as_u64),
                ),
            });
        }
        Ok(acquired)
    }

    fn fetch_member(&self, address: &str, partial: bool) -> Result<Option<Value>> {
        match self.fetch_address(address) {
            Err(error) if partial && error.is::<IdentityMismatch>() => Ok(None),
            result => result,
        }
    }

    fn acquire_season(
        &self,
        request: &AcquisitionRequest,
        show: u64,
        season: SeasonRoute,
        partial: bool,
    ) -> Result<Acquired> {
        let task = &request.task;
        let address = format!("season:{show}/{}", season.number);
        let record = self.fetch_member(&address, partial)?;
        let mut acquired = Acquired::default();
        if let Some(record) = &record {
            if record["id"].as_u64() != Some(season.id) {
                if partial {
                    return Ok(require_parent(request));
                }
                return Err(OutdatedListing(format!(
                    "TMDB season {} is no longer at {address}",
                    season.id
                ))
                .into());
            }
            let episodes = array(record, "episodes")?;
            let mut reused = BTreeSet::new();
            if partial {
                match self.season_plan(request, &address, show, season, episodes)? {
                    SeasonPlan::All => {}
                    SeasonPlan::ReconcileShow => return Ok(require_parent(request)),
                    SeasonPlan::Selective(keys) => reused = keys,
                }
            }
            if self.domains.contains("episode") {
                acquired.tasks = episode_tasks(
                    &request.root,
                    show,
                    season,
                    request.members.as_deref().filter(|_| partial),
                    episodes,
                    &reused,
                )
                .with_context(|| format!("Invalid TMDB episode listing in {address}"))?;
            }
            acquired.part = Some(json!(Part::Season {
                id: season.id,
                members: request.members.clone(),
                reused,
            }));
        } else if partial {
            return Ok(require_parent(request));
        }
        acquired.records.push(Snapshot {
            key: task.key.clone(),
            value: record,
            descriptor: record_descriptor(
                task.descriptor.parent.clone(),
                Some(address),
                task.descriptor
                    .metadata
                    .get("season_id")
                    .and_then(Value::as_u64),
            ),
        });
        Ok(acquired)
    }

    fn acquire_episode(
        &self,
        request: &AcquisitionRequest,
        show: u64,
        season: SeasonRoute,
        episode: EpisodeRoute,
        partial: bool,
        listed_parent_matches: bool,
    ) -> Result<Acquired> {
        let task = &request.task;
        if partial
            && request.stored.as_ref().is_some_and(|stored| {
                stored["parent"]
                    .as_str()
                    .is_some_and(|parent| parent != request.root)
                    || stored["season_id"]
                        .as_u64()
                        .is_some_and(|id| id != season.id)
            })
        {
            return Ok(require_parent(request));
        }
        let address = format!("episode:{show}/{}/{}", season.number, episode.number);
        let record = self.fetch_member(&address, partial)?;
        if partial
            && record
                .as_ref()
                .is_none_or(|record| !matches_episode(record, show, episode.id))
        {
            return Ok(require_parent(request));
        }
        if !listed_parent_matches
            && record.as_ref().and_then(|record| record["id"].as_u64()) != Some(episode.id)
        {
            return Err(OutdatedListing(format!(
                "TMDB episode {} at {address} belongs to another season or show",
                episode.id
            ))
            .into());
        }
        let episode_id = if let Some(record) = &record {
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
            id(record, "id")?
        } else {
            episode.id
        };
        let key = format!("episode:{episode_id}");
        let mut acquired = Acquired {
            part: Some(json!(Part::Episode {
                season_id: season.id,
                number: episode.number,
                key: key.clone()
            })),
            ..Acquired::default()
        };
        if self.domains.contains("episode") {
            acquired.records.push(Snapshot {
                key,
                value: record,
                descriptor: record_descriptor(
                    task.descriptor.parent.clone(),
                    Some(address),
                    Some(season.id),
                ),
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
        if let Some(record) = self.fetch_address(&task.key)? {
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
                    descriptor: record_descriptor(
                        Some(root.into()),
                        Some(format!("episode:{show}/{season}/{number}")),
                        Some(season_id),
                    ),
                });
            } else {
                let mut task = episode_task(
                    root,
                    show,
                    SeasonRoute {
                        id: season_id,
                        number: season,
                    },
                    partial,
                    route,
                    true,
                );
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
            return Ok(require_parent(request));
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
        let Some(record) = self
            .fetch_member(&address, true)?
            .filter(|record| matches_episode(record, show, expected))
        else {
            return Ok(require_parent(request));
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
            descriptor: record_descriptor(Some(root.clone()), Some(address), Some(season.id)),
        });
        Ok(acquired)
    }
}

fn record_descriptor(
    parent: Option<String>,
    address: Option<String>,
    season_id: Option<u64>,
) -> TaskDescriptor {
    let mut descriptor = TaskDescriptor {
        parent,
        ..TaskDescriptor::default()
    };
    if let Some(address) = address {
        descriptor
            .metadata
            .insert("address".into(), Value::from(address));
    }
    if let Some(id) = season_id {
        descriptor
            .metadata
            .insert("season_id".into(), Value::from(id));
    }
    descriptor
}

fn require_parent(request: &AcquisitionRequest) -> Acquired {
    let root = &request.root;
    let reason = &request.task.key;
    let mut descriptor = TaskDescriptor {
        trigger: trakkin_mappings_source::TaskTrigger {
            parent_move: Some(format!("tmdb:{root}:{reason}")),
            ..Default::default()
        },
        ..TaskDescriptor::default()
    };
    descriptor.require(AcquisitionIntent::Full);
    Acquired {
        related: vec![WorkRequest {
            root: root.clone(),
            descriptor,
        }],
        ..Acquired::default()
    }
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
    season: SeasonRoute,
    partial_members: Option<&[String]>,
    listing: &[Value],
    reused: &BTreeSet<u64>,
) -> Result<Vec<TaskRequest>> {
    let SeasonRoute {
        id: season_id,
        number: season_number,
    } = season;
    let partial = partial_members.is_some();
    let members: BTreeSet<_> = partial_members
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect();
    let single = |route, listed| {
        let mut task = episode_task(root, show, season, partial, route, listed);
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
        let listed = episode["season_number"].as_u64() == Some(season_number)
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
            key: format!("@episode-batch:{show}:{season_number}:{}", first.number),
            descriptor: TaskDescriptor {
                parent: Some(root.into()),
                stage: Some(json!(TaskStage::EpisodeBatch {
                    show,
                    season: season_number,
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
    season: SeasonRoute,
    partial: bool,
    route: EpisodeRoute,
    listed_parent_matches: bool,
) -> TaskRequest {
    let EpisodeRoute { number, id } = route;
    let SeasonRoute {
        id: season_id,
        number: season,
    } = season;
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
