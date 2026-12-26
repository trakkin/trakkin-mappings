use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use chrono::{DateTime, NaiveDate};
use serde_json::{Value, json};
use trakkin_mappings_source::{
    AcquisitionIntent, AcquisitionRequest, TaskDescriptor,
    http::{array, id},
};

use crate::{Tmdb, episode_groups::GroupChanges, season_refresh::SeasonCounts};

#[derive(Default)]
pub(super) struct SeriesChanges {
    pub seasons: BTreeSet<u64>,
    pub grown: BTreeSet<u64>,
    pub episodes: BTreeMap<u64, AcquisitionIntent>,
    pub groups: GroupChanges,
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

impl Tmdb {
    // Without a complete account of the changes, reconcile the whole show.
    pub(super) fn series_changes(
        &self,
        request: &AcquisitionRequest,
        record: &Value,
        windows: &[(String, String)],
        hierarchy: &str,
        counts: Option<&SeasonCounts>,
    ) -> Result<Option<SeriesChanges>> {
        let Some(stored) = &request.stored else {
            return Ok(None);
        };
        let seasons = self.domains.contains("season");
        let episodes = self.domains.contains("episode");
        if windows.is_empty() || (episodes && !seasons) {
            return Ok(None);
        }
        let stored_hash = stored["hierarchy"].as_str().or_else(|| {
            request
                .task
                .descriptor
                .metadata
                .get("hierarchy")
                .and_then(Value::as_str)
        });
        let mut changes = SeriesChanges::default();
        if stored_hash != Some(hierarchy) {
            let Some(grown) = counts.and_then(|counts| counts.grown_seasons(stored)) else {
                return Ok(None);
            };
            changes.grown = grown;
        }
        let known = array(record, "seasons")?
            .iter()
            .map(|season| id(season, "id"))
            .collect::<Result<BTreeSet<_>>>()?;
        if changes.observe(&known, &record["changes"]).is_none() {
            return Ok(None);
        }
        let show = id(record, "id")?;
        for (start, end) in windows.iter().skip(1) {
            let history = self.http.json_optional(
                "GET /tv/{id}/changes",
                self.http
                    .client
                    .get(format!("{}/tv/{show}/changes", self.endpoint))
                    .bearer_auth(&self.token)
                    .query(&[("start_date", start), ("end_date", end)]),
            )?;
            if history
                .as_ref()
                .and_then(|history| changes.observe(&known, history))
                .is_none()
            {
                return Ok(None);
            }
        }
        if (!seasons || !episodes) && (!changes.seasons.is_empty() || !changes.episodes.is_empty())
        {
            return Ok(None);
        }
        Ok(changes.grown.is_subset(&changes.seasons).then_some(changes))
    }
}

impl SeriesChanges {
    fn observe(&mut self, known: &BTreeSet<u64>, history: &Value) -> Option<()> {
        if history["total_pages"]
            .as_u64()
            .is_some_and(|pages| pages > 1)
        {
            return None;
        }
        let changes = history["changes"].as_array()?;
        if changes.is_empty() {
            self.seasons.extend(known);
            return Some(());
        }
        for change in changes {
            let key = change["key"].as_str()?;
            if metadata_key(key) {
                continue;
            }
            if matches!(key, "episode_groups" | "episode_group") {
                self.groups.observe(key, change);
                continue;
            }
            let field = match key {
                "season" => "season_id",
                "episode" => "episode_id",
                _ => return None,
            };
            let items = change["items"]
                .as_array()
                .filter(|items| !items.is_empty())?;
            for item in items {
                let ids: BTreeSet<_> = ["value", "original_value"]
                    .iter()
                    .filter_map(|value| item[*value][field].as_u64().filter(|id| *id > 0))
                    .collect();
                if ids.is_empty() {
                    return None;
                }
                if key == "season" {
                    if !ids.is_subset(known) {
                        return None;
                    }
                    self.seasons.extend(ids);
                    continue;
                }
                let route_changed = ["episode_number", "season_number", "series_id", "show_id"]
                    .iter()
                    .any(|field| {
                        match (item["original_value"].get(field), item["value"].get(field)) {
                            (Some(before), Some(after)) => before != after,
                            _ => false,
                        }
                    });
                let change = if ids.len() > 1
                    || item["value"][field].as_u64().is_none()
                    || item["action"]
                        .as_str()
                        .is_some_and(|action| action != "updated")
                    || route_changed
                {
                    AcquisitionIntent::Membership
                } else {
                    AcquisitionIntent::Metadata
                };
                for id in ids {
                    self.episodes
                        .entry(id)
                        .and_modify(|current| *current = (*current).max(change))
                        .or_insert(change);
                }
            }
        }
        Some(())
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
