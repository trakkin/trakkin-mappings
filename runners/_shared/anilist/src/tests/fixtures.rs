use std::time::Duration;

use serde_json::{Value, json};
use trakkin_mappings_source::{
    Discovered, Discovery, Mode, Page, Source,
    testing::{Reply, reply},
};

use crate::{AniList, Media};

pub(super) const DAY: i64 = 86_400;
pub(super) const BOOTSTRAP_AT: i64 = 1_800_000_000;

pub(super) fn manga_provider(endpoint: &str) -> AniList {
    AniList::with_endpoint_and_interval(Media::Manga, endpoint, Duration::ZERO).unwrap()
}

pub(super) fn anime_provider(endpoint: &str) -> AniList {
    AniList::with_endpoint_and_interval(Media::Anime, endpoint, Duration::ZERO).unwrap()
}

pub(super) fn latest_response(latest: u64) -> Reply {
    reply(
        "LatestId",
        json!({"data":{"Media":if latest == 0 { Value::Null } else { json!({"id":latest}) }}}),
    )
}

pub(super) fn media_response(records: &[Value]) -> Value {
    json!({"data":{"Page":{"pageInfo":{"hasNextPage":records.len()==50},"media":records}}})
}

pub(super) fn airing_response(has_next: bool, schedules: Vec<Value>) -> Value {
    json!({"data":{"Page":{"pageInfo":{"hasNextPage":has_next},"airingSchedules":schedules}}})
}

pub(super) fn airing_evidence(id: u64, more: bool, nodes: Vec<Value>) -> Reply {
    reply(
        "AiringEvidence",
        json!({
            "data":{"Page":{"media":[{"id":id,"airingSchedule":{"pageInfo":{"hasNextPage":more},"nodes":nodes}}]}}
        }),
    )
}

pub(super) fn dirty_keys(page: &Page) -> Vec<&str> {
    page.changes.iter().map(Discovered::key).collect()
}

pub(super) fn payload<'a>(page: &'a Page, key: &str) -> &'a Value {
    match &page
        .changes
        .iter()
        .find(|change| change.key() == key)
        .unwrap()
        .action
    {
        Discovery::Observe { payload } => payload,
        _ => panic!("Expected inline observation"),
    }
}

pub(super) fn discover_incremental(
    provider: &mut AniList,
    watermark: i64,
    until: i64,
) -> anyhow::Result<Page> {
    let mut cursor = Value::Null;
    let mut changes = Vec::new();
    loop {
        let page = provider.discover(Mode::Incremental, Some(watermark), &cursor, until)?;
        changes.extend(page.changes);
        let Some(next) = page.next else { break };
        cursor = next;
    }
    changes.sort_by(|left, right| left.key().cmp(right.key()));
    Ok(Page {
        changes,
        next: None,
        ..Page::default()
    })
}
