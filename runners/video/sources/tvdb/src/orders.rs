use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use trakkin_mappings_source::{
    Acquired, AcquisitionIntent, Snapshot, TaskDescriptor, content_hash,
    http::{array, id},
    storage::Record,
};

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Part {
    Series {
        record: Value,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        retained_orders: BTreeMap<String, String>,
    },
    Order {
        order: String,
        page: u64,
        episodes: Vec<Value>,
    },
}

pub(super) struct SeriesOrders {
    pub names: Vec<String>,
    signatures: BTreeMap<String, String>,
}

struct FilteredOrder {
    members: Vec<Value>,
    disagreements: BTreeMap<String, Vec<Value>>,
    complete: bool,
}

impl SeriesOrders {
    pub fn read(series: &Value) -> Result<Self> {
        let default_type = id(series, "defaultSeasonType")?;
        let mut types = BTreeMap::new();
        let mut names = Vec::new();
        let mut seen = BTreeSet::new();
        for kind in array(series, "seasonTypes")? {
            let order = kind["type"].as_str().context("Missing TVDB season type")?;
            ensure!(
                !order.is_empty()
                    && order
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'),
                "Invalid TVDB season type"
            );
            ensure!(seen.insert(order), "Duplicate TVDB season type");
            names.push(order.to_owned());
            ensure!(
                types.insert(id(kind, "id")?, order).is_none(),
                "Duplicate TVDB season type ID"
            );
        }
        ensure!(
            types.is_empty() || types.contains_key(&default_type),
            "TVDB default season type is missing from available orders"
        );
        let signatures = order_signatures(series, default_type, &types)?;
        Ok(Self { names, signatures })
    }

    pub fn reusable(
        &self,
        descriptor: &TaskDescriptor,
        stored: Option<&Value>,
    ) -> BTreeMap<String, String> {
        if descriptor.requires_full()
            || descriptor
                .requirements
                .intents
                .contains(&AcquisitionIntent::Ordering)
            || descriptor
                .requirements
                .intents
                .contains(&AcquisitionIntent::Membership)
        {
            return BTreeMap::new();
        }
        let Some(stored) = stored else {
            return BTreeMap::new();
        };
        self.signatures
            .iter()
            .filter(|(order, signature)| {
                stored["order_signatures"][*order].as_str() == Some(signature.as_str())
            })
            .map(|(order, signature)| (order.clone(), signature.clone()))
            .collect()
    }
}

fn order_signatures(
    series: &Value,
    default_type: u64,
    types: &BTreeMap<u64, &str>,
) -> Result<BTreeMap<String, String>> {
    if series["isOrderRandomized"] == true {
        return Ok(BTreeMap::new());
    }
    let Some(seasons) = series["seasons"].as_array() else {
        return Ok(BTreeMap::new());
    };
    let series_id = id(series, "id")?;
    let mut by_type = BTreeMap::<u64, BTreeMap<u64, (u64, &Value)>>::new();
    let mut incomplete = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for season in seasons {
        let Some(kind) = season["type"]["id"]
            .as_u64()
            .filter(|kind| types.contains_key(kind))
        else {
            return Ok(BTreeMap::new());
        };
        let season_id = id(season, "id")?;
        if !seen.insert(season_id) {
            return Ok(BTreeMap::new());
        }
        let Some(number) = season["number"].as_u64() else {
            incomplete.insert(kind);
            continue;
        };
        if !season["seriesId"].is_null() && season["seriesId"].as_u64() != Some(series_id)
            || !season["type"]["type"].is_null()
                && season["type"]["type"].as_str() != Some(types[&kind])
            || by_type
                .entry(kind)
                .or_default()
                .insert(number, (season_id, &season["lastUpdated"]))
                .is_some()
        {
            incomplete.insert(kind);
        }
    }
    by_type
        .into_iter()
        .filter(|(kind, _)| !incomplete.contains(kind))
        .map(|(kind, seasons)| {
            let signature = content_hash(&json!({
                "version":1,"kind":kind,"default":kind == default_type,
                "randomized":series["isOrderRandomized"],"seasons":seasons,
            }))?;
            Ok((types[&kind].into(), signature))
        })
        .collect()
}

pub(super) fn assemble(
    root: &str,
    pieces: &[Acquired],
    saved: &mut dyn FnMut(&str) -> Result<Option<Record>>,
) -> Result<Vec<Snapshot>> {
    let mut series = None;
    let mut parts = BTreeMap::new();
    for part in pieces.iter().filter_map(|piece| piece.part.as_ref()) {
        match Part::deserialize(part).context("Invalid TVDB acquisition part")? {
            Part::Series {
                record,
                retained_orders,
            } => {
                ensure!(
                    series.replace((record, retained_orders)).is_none(),
                    "Duplicate TVDB series outcome"
                );
            }
            Part::Order {
                order,
                page,
                episodes,
            } => {
                ensure!(
                    parts.insert((order, page), episodes).is_none(),
                    "Duplicate TVDB order outcome"
                );
            }
        }
    }
    let Some((series, retained_orders)) = series else {
        ensure!(parts.is_empty(), "TVDB order outcome lacks its series");
        return Ok(pieces
            .iter()
            .flat_map(|piece| piece.records.clone())
            .collect());
    };
    let series_id = id(&series, "id")?;
    let definitions = SeriesOrders::read(&series)?;
    let mut orders = BTreeMap::<String, Vec<Value>>::new();
    for ((order, _), episodes) in parts {
        orders.entry(order).or_default().extend(episodes);
    }
    let mut complete = BTreeMap::new();
    let mut disagreements = BTreeMap::new();
    for (order, episodes) in &mut orders {
        let filtered = filter_ordered_episodes(std::mem::take(episodes), series_id, order)?;
        *episodes = filtered.members;
        complete.insert(order.clone(), filtered.complete);
        if !filtered.disagreements.is_empty() {
            disagreements.insert(order.clone(), json!(filtered.disagreements));
        }
    }
    let mut order_details = BTreeMap::new();
    if !retained_orders.is_empty() {
        let Some(previous) = saved(root)? else {
            anyhow::bail!("Missing saved TVDB series orders")
        };
        ensure!(
            !previous.deleted && id(&previous.payload["series"], "id")? == series_id,
            "Saved TVDB orders belong to a different series"
        );
        for (order, signature) in retained_orders {
            ensure!(
                definitions.signatures.get(&order) == Some(&signature)
                    && previous.metadata["order_signatures"][&order].as_str() == Some(&signature)
                    && previous.payload["episode_order_complete"][&order] == true,
                "Saved TVDB {order} order no longer matches the acquisition plan"
            );
            let episodes = previous.payload["episode_orders"][&order]
                .as_array()
                .context("Missing retained TVDB order membership")?;
            ensure!(
                orders.insert(order.clone(), episodes.clone()).is_none(),
                "TVDB order both acquired and retained"
            );
            if let Some(details) = previous.payload["episode_order_details"].get(&order) {
                let details = details
                    .as_object()
                    .context("Invalid saved TVDB order details")?;
                order_details.insert(order.clone(), details.clone());
            }
            if let Some(raw) = previous.payload["episode_order_disagreements"].get(&order) {
                disagreements.insert(order.clone(), raw.clone());
            }
            complete.insert(order, true);
        }
    }
    ensure!(
        orders.len() == definitions.names.len()
            && definitions
                .names
                .iter()
                .all(|order| orders.contains_key(order)),
        "Missing or unexpected TVDB order outcome"
    );
    for (order, episodes) in &mut orders {
        for episode in episodes {
            let object = episode
                .as_object_mut()
                .context("Invalid TVDB order member")?;
            let fields = std::mem::take(object);
            let mut details = serde_json::Map::new();
            for (key, value) in fields {
                if placement_field(&key) {
                    object.insert(key, value);
                } else {
                    details.insert(key, value);
                }
            }
            if !details.is_empty() {
                let id = id(episode, "id")?;
                ensure!(
                    order_details
                        .entry(order.clone())
                        .or_default()
                        .insert(id.to_string(), Value::Object(details))
                        .is_none(),
                    "Duplicate TVDB order metadata"
                );
            }
        }
    }
    let signatures: BTreeMap<_, _> = definitions
        .signatures
        .into_iter()
        .filter(|(order, _)| complete.get(order) == Some(&true))
        .collect();
    let mut descriptor = TaskDescriptor::default();
    descriptor
        .metadata
        .insert("order_signatures".into(), json!(signatures));
    let mut payload =
        json!({"series":series,"episode_orders":orders,"episode_order_complete":complete});
    if !order_details.is_empty() {
        payload["episode_order_details"] = json!(order_details);
    }
    if !disagreements.is_empty() {
        payload["episode_order_disagreements"] = json!(disagreements);
    }
    Ok(vec![Snapshot {
        key: root.into(),
        value: Some(payload),
        descriptor,
    }])
}

fn placement_field(key: &str) -> bool {
    matches!(
        key,
        "id" | "seriesId"
            | "seasonNumber"
            | "number"
            | "absoluteNumber"
            | "airsBeforeSeason"
            | "airsAfterSeason"
            | "airsBeforeEpisode"
    )
}

fn placement_fields(episode: &Value) -> impl Iterator<Item = (&String, &Value)> {
    episode
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, _)| placement_field(key))
}

fn filter_ordered_episodes(
    episodes: Vec<Value>,
    series_id: u64,
    order: &str,
) -> Result<FilteredOrder> {
    let mut groups = BTreeMap::<u64, Vec<usize>>::new();
    for (index, episode) in episodes.iter().enumerate() {
        groups.entry(id(episode, "id")?).or_default().push(index);
    }
    let mut members = episodes.into_iter().map(Some).collect::<Vec<_>>();
    let mut skipped = 0;
    let mut disagreements = BTreeMap::new();
    for (episode_id, indices) in groups {
        let [first_index, duplicates @ ..] = indices.as_slice() else {
            continue;
        };
        if duplicates.is_empty() {
            continue;
        }
        let first = members[*first_index].take().unwrap();
        let mut variants = vec![first];
        for &index in duplicates {
            let duplicate = members[index].take().unwrap();
            if duplicate != variants[0] {
                variants.push(duplicate);
            }
        }
        if variants.len() == 1 {
            members[*first_index] = variants.pop();
            continue;
        }

        let same_placement = variants[1..]
            .iter()
            .all(|episode| placement_fields(&variants[0]).eq(placement_fields(episode)));
        let canonical_variants = variants
            .into_iter()
            .map(|raw| Ok((trakkin_mappings_source::canonical_json(&raw)?, raw)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        if same_placement {
            members[*first_index] = canonical_variants.values().next().cloned();
        } else {
            skipped += 1;
        }
        disagreements.insert(
            episode_id.to_string(),
            canonical_variants.into_values().collect(),
        );
    }
    if skipped > 0 {
        eprintln!(
            "Warning: {skipped} TVDB episodes in series {series_id}, order {order} have conflicting placements and are left out; see episode_order_disagreements"
        );
    }
    Ok(FilteredOrder {
        members: members.into_iter().flatten().collect(),
        disagreements,
        complete: skipped == 0,
    })
}

pub(super) fn covers_catalogue_child(key: &str, record: &Value, parent: &Value) -> bool {
    let series = &parent["series"];
    let Ok(series_id) = id(series, "id") else {
        return false;
    };
    if series["isOrderRandomized"] == true || record["seriesId"].as_u64() != Some(series_id) {
        return false;
    }
    let contains_season = |season: &Value| {
        let Ok(season_id) = id(season, "id") else {
            return false;
        };
        series["seasons"].as_array().is_some_and(|seasons| {
            let mut candidates = seasons
                .iter()
                .filter(|entry| entry["id"].as_u64() == Some(season_id));
            candidates.next().is_some_and(|entry| {
                season["number"].is_u64()
                    && season["type"]["id"].is_u64()
                    && season["type"]["type"].is_string()
                    && entry["number"] == season["number"]
                    && entry["type"]["id"] == season["type"]["id"]
                    && entry["type"]["type"] == season["type"]["type"]
                    && (entry["seriesId"].is_null() || entry["seriesId"] == series["id"])
            }) && candidates.next().is_none()
        })
    };
    if key.starts_with("season:") {
        return contains_season(record);
    }
    if !key.starts_with("episode:")
        || episode_membership(record).is_none()
        || !contains_season(&record["seasons"][0])
        || parent["episode_order_complete"]["official"] != true
        || parent["episode_orders"]
            .as_object()
            .is_none_or(|orders| orders.len() != 1)
    {
        return false;
    }
    parent["episode_orders"]["official"]
        .as_array()
        .is_some_and(|episodes| {
            episodes.iter().any(|entry| {
                [
                    "id",
                    "seriesId",
                    "seasonNumber",
                    "number",
                    "absoluteNumber",
                    "airsBeforeSeason",
                    "airsAfterSeason",
                    "airsBeforeEpisode",
                ]
                .iter()
                .all(|key| entry[*key] == record[*key])
            })
        })
}

pub(super) fn episode_membership(record: &Value) -> Option<String> {
    let [season] = record["seasons"].as_array()?.as_slice() else {
        return None;
    };
    let series = id(record, "seriesId").ok()?;
    let season_id = id(season, "id").ok()?;
    let kind = id(&season["type"], "id").ok()?;
    let number = record["number"].as_u64()?;
    let season_number = record["seasonNumber"].as_u64()?;
    if season["type"]["type"] != "official"
        || season["seriesId"].as_u64() != Some(series)
        || season["number"].as_u64() != Some(season_number)
    {
        return None;
    }
    content_hash(&json!({
        "version":1,"series":series,"season_id":season_id,"type_id":kind,
        "season_number":season_number,"number":number,"absolute":record["absoluteNumber"],
        "before_season":record["airsBeforeSeason"],"after_season":record["airsAfterSeason"],
        "before_episode":record["airsBeforeEpisode"],
    }))
    .ok()
}
