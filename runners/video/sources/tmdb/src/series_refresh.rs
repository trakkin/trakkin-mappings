use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use chrono::{DateTime, NaiveDate};
use serde_json::{Value, json};
use trakkin_mappings_source::{
    AcquisitionRequest, TaskDescriptor,
    http::{array, id},
};

use crate::episode_groups::GroupChanges;

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum EpisodeChange {
    Metadata,
    Membership,
}

pub(super) enum Refresh {
    Full,
    None,
    Selected {
        seasons: BTreeSet<u64>,
        episodes: BTreeMap<u64, EpisodeChange>,
    },
}

pub(super) fn hierarchy_signature(record: &Value) -> Result<String> {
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
    let seasons = seasons.into_iter().map(|(id, number, count)| {
        json!({"id": id, "season_number": number, "episode_count": count})
    }).collect::<Vec<_>>();
    trakkin_mappings_source::content_hash(&json!({
        "seasons": seasons,
        "number_of_seasons": record["number_of_seasons"],
        "number_of_episodes": record["number_of_episodes"],
    }))
}

pub(super) fn refresh_plan(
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

pub(super) fn plan_changes(
    record: &Value,
    history: &Value,
    group_changes: &mut GroupChanges,
) -> Refresh {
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
    pub(super) fn merged(self, next: Self) -> Self {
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

pub(super) fn change_windows(descriptor: &TaskDescriptor) -> Vec<(String, String)> {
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
