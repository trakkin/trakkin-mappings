use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use trakkin_mappings_source::{Acquired, Snapshot, TaskDescriptor};

use crate::{array, id};

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Part {
    Series {
        record: Value,
    },
    Order {
        order: String,
        page: u64,
        episodes: Vec<Value>,
    },
}

struct FilteredOrder {
    members: Vec<Value>,
    disagreements: BTreeMap<String, Vec<Value>>,
    complete: bool,
}

pub(super) fn names(series: &Value) -> Result<Vec<&str>> {
    let default_type = id(series, "defaultSeasonType")?;
    let mut types = BTreeSet::new();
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
        names.push(order);
        ensure!(
            types.insert(id(kind, "id")?),
            "Duplicate TVDB season type ID"
        );
    }
    ensure!(
        types.is_empty() || types.contains(&default_type),
        "TVDB default season type is missing from available orders"
    );
    Ok(names)
}

pub(super) fn assemble(root: &str, pieces: &[Acquired]) -> Result<Vec<Snapshot>> {
    let mut series = None;
    let mut parts = BTreeMap::new();
    for part in pieces.iter().filter_map(|piece| piece.part.as_ref()) {
        match Part::deserialize(part).context("Invalid TVDB acquisition part")? {
            Part::Series { record } => {
                ensure!(
                    series.replace(record).is_none(),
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
    let Some(series) = series else {
        ensure!(parts.is_empty(), "TVDB order outcome lacks its series");
        return Ok(pieces
            .iter()
            .flat_map(|piece| piece.records.clone())
            .collect());
    };
    let series_id = id(&series, "id")?;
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
    let mut order_details = BTreeMap::<String, serde_json::Map<String, Value>>::new();
    let names = names(&series)?;
    ensure!(
        orders.len() == names.len() && names.iter().all(|order| orders.contains_key(*order)),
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
        descriptor: TaskDescriptor::default(),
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
