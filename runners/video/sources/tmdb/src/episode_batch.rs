use trakkin_mappings_source::http::{BodyLimit, HttpStatusError};

use crate::*;

const APPEND_LIMIT: usize = 20;
pub(super) const EPISODES_PER_BATCH: usize = (APPEND_LIMIT - 1) / 2;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EpisodeRoute {
    pub number: u64,
    pub id: u64,
}

impl Tmdb {
    pub(super) fn fetch_episode_batch(
        &self,
        show: u64,
        season: u64,
        season_id: u64,
        routes: &[EpisodeRoute],
    ) -> Result<BTreeMap<u64, Value>> {
        let unique_ids: BTreeSet<_> = routes.iter().map(|route| route.id).collect();
        ensure!(
            show > 0
                && season_id > 0
                && (2..=EPISODES_PER_BATCH).contains(&routes.len())
                && unique_ids.len() == routes.len()
                && !unique_ids.contains(&0)
                && routes
                    .windows(2)
                    .all(|pair| pair[0].number < pair[1].number),
            "Invalid TMDB episode batch"
        );
        let season_path = format!("season/{season}");
        let mut append = vec![season_path.clone()];
        for route in routes {
            let path = format!("{season_path}/episode/{}", route.number);
            append.push(format!("{path}/external_ids"));
            append.push(path);
        }
        let response = match self.http.json_optional(
            "GET /tv/{id}",
            self.http
                .client
                .get(format!("{}/tv/{show}", self.endpoint))
                .bearer_auth(&self.token)
                .query(&[("append_to_response", append.join(","))]),
        ) {
            Ok(Some(response)) => response,
            Ok(None) => return Ok(BTreeMap::new()),
            Err(error)
                if error.is::<BodyLimit>()
                    || error
                        .downcast_ref::<HttpStatusError>()
                        .is_some_and(|error| {
                            matches!(error.status().as_u16(), 400 | 414 | 422)
                        }) =>
            {
                return Ok(BTreeMap::new());
            }
            Err(error) => return Err(error),
        };
        let Some(members) = membership(&response, show, season, season_id, &season_path) else {
            return Ok(BTreeMap::new());
        };
        Ok(routes
            .iter()
            .filter_map(|route| {
                let listed = members.get(&route.number)?;
                if listed["id"].as_u64() != Some(route.id) {
                    return None;
                }
                let path = format!("{season_path}/episode/{}", route.number);
                let record = episode_detail(
                    &response[&path],
                    &response[format!("{path}/external_ids")],
                    listed,
                    show,
                    season,
                    *route,
                )?;
                Some((route.number, record))
            })
            .collect())
    }
}

fn optional_id_matches(record: &Value, key: &str, expected: u64) -> bool {
    record
        .get(key)
        .is_none_or(|value| value.as_u64() == Some(expected))
}

fn membership<'a>(
    response: &'a Value,
    show: u64,
    season: u64,
    season_id: u64,
    path: &str,
) -> Option<BTreeMap<u64, &'a Value>> {
    if response["success"] == false || response["id"].as_u64() != Some(show) {
        return None;
    }
    let mut matches = response["seasons"].as_array()?.iter().filter(|entry| {
        entry["season_number"].as_u64() == Some(season) || entry["id"].as_u64() == Some(season_id)
    });
    let summary = matches.next()?;
    if summary["id"].as_u64() != Some(season_id)
        || summary["season_number"].as_u64() != Some(season)
        || matches.next().is_some()
    {
        return None;
    }
    let listing = &response[path];
    if listing["success"] == false
        || listing["season_number"].as_u64() != Some(season)
        || !optional_id_matches(listing, "id", season_id)
    {
        return None;
    }
    let mut members = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for episode in listing["episodes"].as_array()? {
        if episode["season_number"].as_u64() != Some(season)
            || episode["show_id"].as_u64() != Some(show)
            || !ids.insert(id(episode, "id").ok()?)
            || members
                .insert(episode["episode_number"].as_u64()?, episode)
                .is_some()
        {
            return None;
        }
    }
    Some(members)
}

fn episode_detail(
    detail: &Value,
    external_ids: &Value,
    listed: &Value,
    show: u64,
    season: u64,
    route: EpisodeRoute,
) -> Option<Value> {
    if detail["success"] == false
        || external_ids["success"] == false
        || !optional_id_matches(detail, "id", route.id)
        || !optional_id_matches(detail, "show_id", show)
        || !optional_id_matches(external_ids, "id", route.id)
        || detail["season_number"].as_u64() != Some(season)
        || detail["episode_number"].as_u64() != Some(route.number)
        || detail["name"].as_str().is_none()
        || [
            "name",
            "air_date",
            "runtime",
            "episode_type",
            "overview",
            "production_code",
            "still_path",
        ]
        .iter()
        .any(|key| listed.get(*key) != detail.get(*key))
        || external_ids.get("tvdb_id").is_none()
        || external_ids.get("imdb_id").is_none()
    {
        return None;
    }
    let mut external_ids = external_ids.as_object()?.clone();
    external_ids.remove("id");
    let mut detail = detail.as_object()?.clone();
    detail.insert("id".into(), json!(route.id));
    detail.insert("external_ids".into(), Value::Object(external_ids));
    let mut record = Value::Object(detail);
    prune_payload(&mut record);
    Some(record)
}
