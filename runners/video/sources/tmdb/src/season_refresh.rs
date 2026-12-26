use trakkin_mappings_source::AcquisitionRequest;

use crate::{series_refresh::change_windows, *};

pub(super) const EPISODE_LISTING: &str = "episode_listing_v1";
pub(super) const SEASON_COUNTS: &str = "season_counts_v1";

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SeasonRoute {
    pub id: u64,
    pub number: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SeasonCounts {
    total_seasons: u64,
    total_episodes: u64,
    seasons: Vec<(u64, u64, u64)>,
}

pub(super) struct EpisodeListing {
    show: u64,
    season: u64,
    members: BTreeMap<u64, (u64, String)>,
}

pub(super) enum SeasonPlan {
    All,
    Selective(BTreeSet<u64>),
    ReconcileShow,
}

#[derive(Debug, Eq, PartialEq)]
enum SeasonHistory {
    Affected(BTreeSet<u64>),
    Uncertain,
    Structural,
}

impl SeasonCounts {
    pub fn read(show: &Value) -> Option<Self> {
        let mut numbers = BTreeSet::new();
        let mut ids = BTreeSet::new();
        let mut seasons = Vec::new();
        for season in show["seasons"].as_array()? {
            let id = id(season, "id").ok()?;
            let number = season["season_number"].as_u64()?;
            if !ids.insert(id) || !numbers.insert(number) {
                return None;
            }
            seasons.push((id, number, season["episode_count"].as_u64()?));
        }
        seasons.sort_unstable();
        Some(Self {
            total_seasons: show["number_of_seasons"].as_u64()?,
            total_episodes: show["number_of_episodes"].as_u64()?,
            seasons,
        })
    }

    pub fn grown_seasons(&self, stored: &Value) -> Option<BTreeSet<u64>> {
        let previous = Self::deserialize(stored.get(SEASON_COUNTS)?).ok()?;
        if previous.total_seasons != self.total_seasons
            || previous.seasons.len() != self.seasons.len()
        {
            return None;
        }
        let mut grown = BTreeSet::new();
        let mut added = 0u64;
        let mut added_regular = 0u64;
        for (&(before_id, before_number, before_count), &(id, number, count)) in
            previous.seasons.iter().zip(&self.seasons)
        {
            if (id, number) != (before_id, before_number) {
                return None;
            }
            let delta = count.checked_sub(before_count)?;
            if delta > 0 {
                grown.insert(id);
                added = added.checked_add(delta)?;
                if number != 0 {
                    added_regular = added_regular.checked_add(delta)?;
                }
            }
        }
        let total_growth = self.total_episodes.checked_sub(previous.total_episodes)?;
        (!grown.is_empty() && (total_growth == added || total_growth == added_regular))
            .then_some(grown)
    }
}

impl EpisodeListing {
    pub fn read(show: u64, season: u64, episodes: &[Value]) -> Result<Option<Self>> {
        let mut members = BTreeMap::new();
        let mut numbers = BTreeSet::new();
        for episode in episodes {
            let id = id(episode, "id")?;
            let Some(number) = episode["episode_number"].as_u64() else {
                return Ok(None);
            };
            if episode["show_id"].as_u64() != Some(show)
                || episode["season_number"].as_u64() != Some(season)
                || !numbers.insert(number)
                || members.contains_key(&id)
            {
                return Ok(None);
            }
            members.insert(
                id,
                (number, trakkin_mappings_source::content_hash(episode)?),
            );
        }
        Ok(Some(Self {
            show,
            season,
            members,
        }))
    }

    pub(super) fn reuse_candidates(
        &self,
        request: &AcquisitionRequest,
        address: &str,
    ) -> BTreeSet<u64> {
        let (Some(stored), Some(members)) = (&request.stored, &request.members) else {
            return BTreeSet::new();
        };
        if stored["address"].as_str() != Some(address)
            || stored["parent"].as_str() != Some(&request.root)
        {
            return BTreeSet::new();
        }
        let members: BTreeSet<_> = members.iter().map(String::as_str).collect();
        self.members
            .iter()
            .filter(|(id, (_, signature))| {
                members.contains(format!("episode:{id}").as_str())
                    && stored[EPISODE_LISTING][id.to_string()].as_str() == Some(signature)
            })
            .map(|(id, _)| *id)
            .collect()
    }

    pub fn signature(&self, id: u64, number: u64) -> Option<&str> {
        self.members
            .get(&id)
            .and_then(|(listed_number, hash)| (*listed_number == number).then_some(hash.as_str()))
    }
}

pub(super) fn matches_episode(record: &Value, show: u64, episode: u64) -> bool {
    record["id"].as_u64() == Some(episode)
        && (record["show_id"].is_null() || record["show_id"].as_u64() == Some(show))
}

pub(super) fn complete_external_ids(record: &Value) -> bool {
    let ids = &record["external_ids"];
    ids.get("tvdb_id").is_some() && ids.get("imdb_id").is_some() && ids["success"] != false
}

impl Tmdb {
    pub(super) fn season_plan(
        &self,
        request: &AcquisitionRequest,
        address: &str,
        show: u64,
        season: SeasonRoute,
        episodes: &[Value],
    ) -> Result<SeasonPlan> {
        let current: BTreeSet<_> = episodes
            .iter()
            .map(|episode| Ok(format!("episode:{}", id(episode, "id")?)))
            .collect::<Result<_>>()?;
        if request
            .members
            .as_ref()
            .is_none_or(|members| members.iter().any(|member| !current.contains(member)))
            || request
                .task
                .descriptor
                .metadata
                .get("expected_episode_count")
                .is_some_and(|count| count.as_u64() != Some(episodes.len() as u64))
        {
            return Ok(SeasonPlan::ReconcileShow);
        }
        if !self.domains.contains("episode")
            || request
                .stored
                .as_ref()
                .is_none_or(|stored| !stored[EPISODE_LISTING].is_object())
        {
            return Ok(SeasonPlan::All);
        }
        let windows = change_windows(&request.task.descriptor);
        if windows.is_empty() {
            return Ok(SeasonPlan::All);
        }
        let Some(listing) = EpisodeListing::read(show, season.number, episodes)? else {
            return Ok(SeasonPlan::All);
        };
        let mut reusable = listing.reuse_candidates(request, address);
        reusable.retain(|id| {
            !request
                .task
                .descriptor
                .requirements
                .affected
                .contains(&format!("episode:{id}"))
        });
        if reusable.len() <= windows.len() {
            return Ok(SeasonPlan::All);
        }
        let season_id = season.id;
        for (start, end) in windows {
            let response = self.http.json_optional(
                "GET /tv/season/{id}/changes",
                self.http
                    .client
                    .get(format!("{}/tv/season/{season_id}/changes", self.endpoint))
                    .bearer_auth(&self.token)
                    .query(&[("start_date", start), ("end_date", end)]),
            )?;
            let Some(response) = response else {
                return Ok(SeasonPlan::All);
            };
            match season_changes(&response, &listing, season_id) {
                SeasonHistory::Affected(changed) => reusable.retain(|id| !changed.contains(id)),
                SeasonHistory::Uncertain => return Ok(SeasonPlan::All),
                SeasonHistory::Structural => return Ok(SeasonPlan::ReconcileShow),
            }
        }
        if reusable.is_empty() {
            return Ok(SeasonPlan::All);
        }
        Ok(SeasonPlan::Selective(reusable))
    }
}

fn season_changes(history: &Value, listing: &EpisodeListing, season_id: u64) -> SeasonHistory {
    if history["success"] == false
        || history
            .get("total_pages")
            .is_some_and(|pages| pages.as_u64() != Some(1))
    {
        return SeasonHistory::Uncertain;
    }
    let Some(changes) = history["changes"].as_array() else {
        return SeasonHistory::Uncertain;
    };
    let mut affected = BTreeSet::new();
    for change in changes {
        let Some(items) = change["items"].as_array().filter(|items| !items.is_empty()) else {
            return SeasonHistory::Uncertain;
        };
        match change["key"].as_str() {
            Some(
                "name" | "overview" | "air_date" | "poster_path" | "images" | "translations"
                | "tv_network",
            ) => continue,
            Some("episode") => {}
            _ => return SeasonHistory::Uncertain,
        }
        for item in items {
            match item["action"].as_str() {
                Some("deleted" | "removed") => return SeasonHistory::Structural,
                Some("created" | "added" | "updated") => {}
                _ => return SeasonHistory::Uncertain,
            }
            let (Some(id), Some(number)) = (
                item["value"]["episode_id"].as_u64().filter(|id| *id > 0),
                item["value"]["episode_number"].as_u64(),
            ) else {
                return SeasonHistory::Uncertain;
            };
            if listing.signature(id, number).is_none()
                || [
                    ("show_id", listing.show),
                    ("series_id", listing.show),
                    ("season_id", season_id),
                    ("season_number", listing.season),
                ]
                .iter()
                .any(|(key, expected)| {
                    item["value"]
                        .get(*key)
                        .is_some_and(|value| value.as_u64() != Some(*expected))
                })
                || [
                    "episode_id",
                    "episode_number",
                    "season_id",
                    "season_number",
                    "show_id",
                    "series_id",
                ]
                .iter()
                .any(|key| {
                    item["original_value"]
                        .get(*key)
                        .zip(item["value"].get(*key))
                        .is_some_and(|(before, after)| before != after)
                })
            {
                return SeasonHistory::Structural;
            }
            affected.insert(id);
        }
    }
    SeasonHistory::Affected(affected)
}
