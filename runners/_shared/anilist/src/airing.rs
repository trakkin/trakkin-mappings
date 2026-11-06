use std::{
    collections::{BTreeMap, BTreeSet},
    num::{NonZeroU32, NonZeroU64},
};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use trakkin_mappings_source::{
    Discovered, ObservedRecord, RefreshPolicy, SupplementalOutcome,
    http::{array, id},
    storage::Entry,
};

use crate::{AniList, Media, client::QueryComplexity};

const AIRING_EVIDENCE_BATCH: usize = 10;
const AIRING_EVIDENCE_PAGE_SIZE: usize = 50;
const MAX_AIRING_EVIDENCE_PAGES: usize = 4;
const AIRING_EVIDENCE_RETRY_SECONDS: u32 = 6 * 3600;
const MAX_AIRING_PAGES: u64 = 100;
const AIRING_OVERLAP_SECONDS: i64 = 14 * 86_400;

impl AniList {
    fn airing_evidence(&mut self, ids: &[u64], page: usize) -> Result<Vec<Value>> {
        let response = self.query(
            "AiringEvidence",
            include_str!("queries/airing_evidence.graphql"),
            json!({"ids":ids,"page":page,"size":AIRING_EVIDENCE_PAGE_SIZE,"batch":ids.len()}),
            false,
        )?;
        let rows = array(&response["Page"], "media")?;
        let mut previous = 0;
        for row in rows {
            let id = id(row, "id")?;
            ensure!(
                id > previous && ids.contains(&id),
                "Unexpected AniList airing evidence media"
            );
            previous = id;
            ensure!(
                row["airingSchedule"]["nodes"]
                    .as_array()
                    .is_none_or(|nodes| nodes.len() <= AIRING_EVIDENCE_PAGE_SIZE),
                "Oversized AniList airing evidence page"
            );
        }
        Ok(rows.to_vec())
    }

    pub(super) fn observe_media(
        &mut self,
        records: BTreeMap<u64, Value>,
    ) -> BTreeMap<u64, ObservedRecord> {
        if self.media == Media::Manga {
            return records
                .into_iter()
                .map(|(id, payload)| (id, payload.into()))
                .collect();
        }
        let mut records: BTreeMap<_, _> = records
            .into_iter()
            .map(|(id, payload)| {
                (
                    id,
                    ObservedRecord {
                        payload,
                        metadata: Some(json!({})),
                    },
                )
            })
            .collect();
        // One long-running show can exhaust the query budget. Keep its schedule off the title request.
        let active: Vec<_> = records
            .iter()
            .filter_map(|(&id, record)| {
                (record.payload["type"] == "ANIME" && record.payload["status"] == "RELEASING")
                    .then_some(id)
            })
            .collect();
        let unavailable = |record: &mut ObservedRecord| {
            record.metadata = Some(json!({"airing_evidence":"unavailable"}));
        };
        'airings: for chunk in active.chunks(AIRING_EVIDENCE_BATCH) {
            let mut pending = chunk.to_vec();
            for page in 1..=MAX_AIRING_EVIDENCE_PAGES {
                if pending.is_empty() {
                    break;
                }
                let mut batches = vec![std::mem::take(&mut pending)];
                while let Some(mut batch) = batches.pop() {
                    let rows = match self.airing_evidence(&batch, page) {
                        Ok(rows) => rows,
                        Err(error) if error.is::<QueryComplexity>() && batch.len() > 1 => {
                            let right = batch.split_off(batch.len() / 2);
                            batches.push(right);
                            batches.push(batch);
                            continue;
                        }
                        Err(error) => {
                            for id in &batch {
                                unavailable(
                                    records.get_mut(id).expect("selected airing evidence media"),
                                );
                            }
                            if error.is::<QueryComplexity>() {
                                continue;
                            }
                            for id in &active {
                                let record =
                                    records.get_mut(id).expect("active airing evidence media");
                                if record.payload.get("airingSchedule").is_none()
                                    || pending.contains(id)
                                    || batches.iter().any(|batch| batch.contains(id))
                                {
                                    unavailable(record);
                                }
                            }
                            break 'airings;
                        }
                    };
                    let observed_at = (self.clock)();
                    for &id in &batch {
                        if !rows.iter().any(|row| row["id"].as_u64() == Some(id)) {
                            unavailable(
                                records
                                    .get_mut(&id)
                                    .expect("selected airing evidence media"),
                            );
                        }
                    }
                    for row in rows {
                        let id = row["id"].as_u64().expect("validated airing evidence media");
                        let record = records
                            .get_mut(&id)
                            .expect("selected airing evidence media");
                        let Some(nodes) = row["airingSchedule"]["nodes"].as_array() else {
                            unavailable(record);
                            continue;
                        };
                        if page == 1 {
                            record.payload["airingSchedule"] = row["airingSchedule"].clone();
                        } else {
                            let schedule = &mut record.payload["airingSchedule"];
                            schedule["nodes"]
                                .as_array_mut()
                                .expect("acquired first airing page")
                                .extend(nodes.iter().cloned());
                            schedule["pageInfo"] = row["airingSchedule"]["pageInfo"].clone();
                        }
                        let count =
                            aired_prefix(&record.payload, observed_at).map(|count| count.get());
                        record.metadata = Some(
                            count.map_or_else(|| json!({}), |count| json!({"airing_prefix":count})),
                        );
                        if row["airingSchedule"]["pageInfo"]["hasNextPage"] == true
                            && nodes.len() == AIRING_EVIDENCE_PAGE_SIZE
                            && count == Some((page * AIRING_EVIDENCE_PAGE_SIZE) as u64)
                        {
                            pending.push(id);
                        }
                    }
                }
            }
        }
        records
    }

    pub(super) fn airing_changes(
        &mut self,
        watermark: i64,
        end: i64,
        known_through: u64,
    ) -> Result<Vec<Discovered>> {
        let start = watermark.saturating_sub(AIRING_OVERLAP_SECONDS).max(0);
        let mut ids = BTreeSet::new();
        let mut windows = vec![(start, end)];
        while let Some((start, end)) = windows.pop() {
            let mut page = 1;
            loop {
                let response = self.query(
                    "AiringSchedules",
                    include_str!("queries/airing_schedules.graphql"),
                    json!({"after":start-1,"before":end+1,"page":page}),
                    false,
                )?;
                let result = &response["Page"];
                let schedules = array(result, "airingSchedules")?;
                let has_next = result["pageInfo"]["hasNextPage"]
                    .as_bool()
                    .context("Missing AniList airing pageInfo")?;
                ensure!(
                    !schedules.is_empty() || !has_next,
                    "Empty AniList airing page with successor"
                );
                for schedule in schedules {
                    let aired = schedule["airingAt"]
                        .as_i64()
                        .context("Missing AniList airingAt")?;
                    ensure!(
                        aired >= start && aired <= end,
                        "AniList airing outside requested window"
                    );
                    let media_id = id(schedule, "mediaId")?;
                    ensure!(
                        media_id <= i32::MAX as u64,
                        "Invalid AniList airing media ID"
                    );
                    ids.insert(media_id);
                }
                if !has_next {
                    break;
                }
                page += 1;
                if page > MAX_AIRING_PAGES {
                    ensure!(
                        start < end,
                        "AniList airing events exceed pagination depth within one second"
                    );
                    let middle = start + (end - start) / 2;
                    windows.push((middle + 1, end));
                    windows.push((start, middle));
                    break;
                }
            }
        }
        Ok(ids
            .into_iter()
            .filter(|id| *id <= known_through)
            .map(|id| Discovered::fetch(format!("media:{id}")))
            .collect())
    }
}

pub(super) fn prepare(
    refresh: RefreshPolicy,
    payload: &Value,
    previous: Option<&Entry>,
    metadata: &mut Value,
) -> (RefreshPolicy, SupplementalOutcome) {
    if metadata["airing_evidence"] != "unavailable" {
        let recovered = previous.is_some_and(|entry| {
            matches!(
                entry.metadata["airing_evidence"].as_str(),
                Some("unavailable" | "historical"),
            )
        });
        return (
            refresh,
            if recovered {
                SupplementalOutcome::Recovered
            } else {
                SupplementalOutcome::None
            },
        );
    }
    if let Some(previous) = previous
        && let Some(prefix) = previous.metadata["airing_prefix"]
            .as_u64()
            .filter(|&n| n > 0)
        && payload["episodes"]
            .as_u64()
            .filter(|&count| count > 0)
            .is_none_or(|count| prefix <= count)
        && payload["nextAiringEpisode"]["episode"]
            .as_u64()
            .filter(|&next| next > 0)
            .is_none_or(|next| prefix < next)
    {
        metadata["airing_prefix"] = json!(prefix);
        metadata["airing_evidence"] = json!("historical");
        let revision = if previous.metadata["airing_evidence"] == "historical" {
            previous.metadata["airing_evidence_revision"].as_i64()
        } else {
            Some(previous.revision)
        };
        if let Some(revision) = revision {
            metadata["airing_evidence_revision"] = json!(revision);
        }
    }
    (
        RefreshPolicy::Rolling {
            interval_seconds: NonZeroU32::new(AIRING_EVIDENCE_RETRY_SECONDS).unwrap(),
        },
        SupplementalOutcome::Failed,
    )
}

fn aired_prefix(payload: &Value, cutoff: i64) -> Option<NonZeroU64> {
    let entries = payload["airingSchedule"]["nodes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if entries.len() > MAX_AIRING_EVIDENCE_PAGES * AIRING_EVIDENCE_PAGE_SIZE {
        return None;
    }
    let next = payload["nextAiringEpisode"]["episode"]
        .as_u64()
        .filter(|&n| n > 0);
    let total = payload["episodes"].as_u64().filter(|&n| n > 0);
    let mut schedule = BTreeMap::new();
    let mut id_set = BTreeSet::new();
    for row in entries {
        let episode = row["episode"].as_u64().filter(|&n| n > 0)?;
        let id = row["id"].as_u64().filter(|&n| n > 0)?;
        let aired = row["airingAt"].as_i64().filter(|&t| t > 0)?;
        if !id_set.insert(id) || schedule.insert(episode, aired).is_some() {
            return None;
        }
    }
    if !schedule.contains_key(&1) {
        return next
            .and_then(|n| n.checked_sub(1))
            .map(|n| total.map_or(n, |total| n.min(total)))
            .and_then(NonZeroU64::new);
    }
    let mut prefix = 0;
    let mut previous = 0;
    for (episode, aired) in schedule {
        if episode != prefix + 1
            || aired < previous
            || aired >= cutoff
            || next.is_some_and(|n| episode >= n)
            || total.is_some_and(|n| episode > n)
        {
            break;
        }
        previous = aired;
        prefix = episode;
    }
    NonZeroU64::new(prefix)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn past_schedule_requires_a_nonconflicting_contiguous_prefix_at_capture_time() {
        let mut native = json!({
            "episodes":12,
            "nextAiringEpisode":{"id":13,"episode":3,"airingAt":200},
            "airingSchedule":{"nodes":[
                {"id":11,"episode":1,"airingAt":10},
                {"id":12,"episode":2,"airingAt":20},
                {"id":13,"episode":3,"airingAt":200},
                {"id":14,"episode":4,"airingAt":220}
            ]}
        });
        assert_eq!(aired_prefix(&native, 15).map(NonZeroU64::get), Some(1));
        assert_eq!(aired_prefix(&native, 100).map(NonZeroU64::get), Some(2));
        assert_eq!(aired_prefix(&native, 250).map(NonZeroU64::get), Some(2));

        native["airingSchedule"]["nodes"][1]["episode"] = json!(5);
        assert_eq!(aired_prefix(&native, 100).map(NonZeroU64::get), Some(1));
        native["airingSchedule"]["nodes"][1]["id"] = json!(11);
        assert!(aired_prefix(&native, 100).is_none());

        assert_eq!(
            aired_prefix(
                &json!({"episodes":12,"nextAiringEpisode":{"episode":6}}),
                100
            )
            .map(NonZeroU64::get),
            Some(5)
        );
        assert!(
            aired_prefix(
                &json!({"airingSchedule":{"nodes":[{"id":17,"episode":7,"airingAt":10}]}}),
                100
            )
            .is_none()
        );
    }
}
