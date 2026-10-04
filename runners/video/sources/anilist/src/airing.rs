use std::collections::BTreeSet;

use anyhow::{Context, Result, ensure};
use serde_json::json;
use trakkin_mappings_source::{
    Discovered,
    http::{array, id},
};

use crate::AniList;

const MAX_AIRING_PAGES: u64 = 100;
const AIRING_OVERLAP_SECONDS: i64 = 14 * 86_400;

impl AniList {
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
