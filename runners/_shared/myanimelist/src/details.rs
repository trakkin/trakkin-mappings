use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use futures_util::{StreamExt, TryStreamExt, stream};
use serde::Deserialize;
use serde_json::{Value, json};
use trakkin_mappings_source::{
    FetchRequest, ObservedRecord,
    http::{BodyLimit, id},
};

use crate::{Media, MyAnimeList, inventory::CatalogueStatus, parse_key};

const IDS_PER_REQUEST: usize = 25;
const DETAIL_CONCURRENCY: usize = 5;
const MAX_EPISODE_PAGES: u64 = 10_000;
const MAX_EPISODE_BYTES: usize = 32 * 1024 * 1024;

#[derive(Deserialize)]
struct BulkResponse {
    data: Vec<BulkRecord>,
    #[serde(default)]
    missing_ids: Vec<u64>,
}

#[derive(Deserialize)]
struct BulkRecord {
    mal_id: u64,
    full: Value,
    episodes: Option<Vec<Value>>,
}

impl MyAnimeList {
    pub(super) async fn detail(&self, identifier: u64) -> Result<Option<Value>> {
        let domain = self.media.domain();
        let request = self
            .http
            .client
            .get(self.endpoint.join(&format!("{domain}/{identifier}/full"))?)
            .header("X-Server-Key", self.server_key.clone());
        let (status, mut response) = self
            .http
            .json_response(&format!("GET /{domain}/{{id}}/full"), request, &[])
            .await?;
        if status == 404 {
            ensure!(
                response["type"] == "ResourceNotFoundException",
                "Tenrai returned an unconfirmed record 404"
            );
            return Ok(None);
        }
        let record = response
            .get_mut("data")
            .context("Missing Tenrai detail data")?
            .take();
        Ok(Some(native_record(self.media, record, identifier)?))
    }

    pub(super) async fn bulk(&self, identifiers: &[u64]) -> Result<Value> {
        let domain = self.media.domain();
        let include = match self.media {
            Media::Anime => "full,episodes",
            Media::Manga => "full",
        };
        let ids = identifiers
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        self.http
            .json(
                &format!("GET /{domain}/bulk"),
                self.http
                    .client
                    .get(self.endpoint.join(&format!("{domain}/bulk"))?)
                    .header("X-Server-Key", self.server_key.clone())
                    .query(&[("ids", ids.as_str()), ("include", include)]),
            )
            .await
    }

    pub(super) async fn anime_episodes(&self, identifier: u64) -> Result<Value> {
        let endpoint = self
            .endpoint
            .join(&format!("anime/{identifier}/episodes"))?;
        let mut episodes = Vec::new();
        let mut last_page = None;
        let mut remaining = MAX_EPISODE_BYTES;
        for page in 1..=MAX_EPISODE_PAGES {
            let mut response = self
                .http
                .json(
                    "GET /anime/{id}/episodes",
                    self.http
                        .client
                        .get(endpoint.clone())
                        .header("X-Server-Key", self.server_key.clone())
                        .query(&[("page", page)]),
                )
                .await?;
            let pagination = &response["pagination"];
            let last = pagination["last_visible_page"]
                .as_u64()
                .context("Missing Tenrai episode page count")?;
            let more = pagination["has_next_page"]
                .as_bool()
                .context("Missing Tenrai episode successor flag")?;
            let rows = response["data"]
                .as_array_mut()
                .context("Missing Tenrai episode page")?;
            ensure!(
                last <= MAX_EPISODE_PAGES
                    && last_page.is_none_or(|expected| last == expected)
                    && more == (page < last)
                    && (page <= last || (last == 0 && page == 1 && rows.is_empty()))
                    && (!rows.is_empty() || (page == 1 && !more)),
                "Incomplete or inconsistent Tenrai episode pagination"
            );
            last_page = Some(last);
            for row in rows.iter() {
                remaining = remaining
                    .checked_sub(serde_json::to_vec(row)?.len() + 1)
                    .context("Tenrai episode collection exceeds its byte limit")?;
            }
            episodes.append(rows);
            if !more {
                return episode_records(identifier, episodes);
            }
        }
        anyhow::bail!("Tenrai episode pagination exceeded its limit")
    }

    async fn missing_detail(&self, identifier: u64, from_batch: bool) -> Result<Option<Value>> {
        if self.media == Media::Manga {
            return self.detail(identifier).await;
        }
        if from_batch {
            let ids = [identifier];
            let mut single = bulk_records(self.media, self.bulk(&ids).await?, &ids)?;
            if let Some(record) = single
                .remove(&identifier)
                .expect("validated singleton result")
            {
                return Ok(Some(record));
            }
        }
        let Some(mut record) = self.detail(identifier).await? else {
            return Ok(None);
        };
        record["episode_records"] = self.anime_episodes(identifier).await?;
        Ok(Some(record))
    }

    pub(super) async fn details(&self, identifiers: &[u64]) -> Result<Vec<Option<Value>>> {
        ensure!(
            !identifiers.is_empty() && identifiers.len() <= IDS_PER_REQUEST,
            "Invalid Tenrai detail batch size"
        );
        let mut ordered = Vec::with_capacity(identifiers.len());
        let mut remaining = vec![identifiers];
        while let Some(batch) = remaining.pop() {
            let response = match self.bulk(batch).await {
                Err(error) if error.is::<BodyLimit>() && batch.len() > 1 => {
                    let (first, second) = batch.split_at(batch.len() / 2);
                    remaining.extend([second, first]);
                    continue;
                }
                result => result?,
            };
            let mut records = bulk_records(self.media, response, batch)?;
            for &identifier in batch {
                let record = records.remove(&identifier).expect("validated bulk result");
                ordered.push(match record {
                    Some(record) => Some(record),
                    None => self.missing_detail(identifier, batch.len() > 1).await?,
                });
            }
        }
        Ok(ordered)
    }

    pub(super) fn fetch_details(
        &self,
        requests: &[FetchRequest],
    ) -> Result<Vec<Option<ObservedRecord>>> {
        let mut seen = BTreeSet::new();
        let mut ids = Vec::with_capacity(requests.len());
        for request in requests {
            let id = parse_key(&request.key, self.media.domain())?;
            ensure!(seen.insert(id), "Duplicate Tenrai fetch key");
            ids.push(id);
        }

        let batches = stream::iter(ids.chunks(IDS_PER_REQUEST).enumerate())
            .map(|(index, chunk)| {
                let details = self.details(chunk);
                async move { details.await.map(|records| (index, records)) }
            })
            .buffer_unordered(DETAIL_CONCURRENCY);
        let mut batches: Vec<_> = self.runtime.block_on(batches.try_collect())?;
        batches.sort_unstable_by_key(|(index, _)| *index);
        Ok(batches
            .into_iter()
            .flat_map(|(_, records)| records)
            .map(|record| record.map(Into::into))
            .collect())
    }
}

fn episode_records(anime_id: u64, episodes: Vec<Value>) -> Result<Value> {
    let mut by_number = BTreeMap::new();
    for (index, episode) in episodes.into_iter().enumerate() {
        let number = episode["mal_id"].as_u64().with_context(|| {
            format!(
                "Tenrai anime:{anime_id} episode row {} needs a nonnegative integer mal_id",
                index + 1
            )
        })?;
        ensure!(
            by_number.insert(number, episode).is_none(),
            "Duplicate Tenrai episode number {number} for anime:{anime_id}"
        );
    }
    Ok(Value::Array(by_number.into_values().collect()))
}

pub(super) fn bulk_records(
    media: Media,
    response: Value,
    identifiers: &[u64],
) -> Result<BTreeMap<u64, Option<Value>>> {
    let response: BulkResponse = serde_json::from_value(response)
        .map_err(|_| anyhow::anyhow!("Invalid Tenrai bulk response"))?;
    let mut records = BTreeMap::new();
    for row in response.data {
        ensure!(
            identifiers.contains(&row.mal_id) && !records.contains_key(&row.mal_id),
            "Duplicate or unrequested Tenrai bulk record"
        );
        let mut record = native_record(media, row.full, row.mal_id)?;
        if media == Media::Anime {
            record["episode_records"] = episode_records(
                row.mal_id,
                row.episodes.with_context(|| {
                    format!(
                        "Missing Tenrai bulk episode collection for anime:{}",
                        row.mal_id
                    )
                })?,
            )?;
        }
        records.insert(row.mal_id, Some(record));
    }
    for identifier in response.missing_ids {
        ensure!(
            identifiers.contains(&identifier) && !records.contains_key(&identifier),
            "Duplicate, conflicting or unrequested Tenrai missing ID"
        );
        records.insert(identifier, None);
    }
    ensure!(
        records.len() == identifiers.len(),
        "Incomplete Tenrai detail batch"
    );
    Ok(records)
}

fn native_record(media: Media, record: Value, identifier: u64) -> Result<Value> {
    ensure!(
        record["relations"].is_array(),
        "Missing Tenrai full-detail relations"
    );
    let status = CatalogueStatus::from_approval(&record)?;
    native_metadata(media, record, identifier, status)
}

pub(super) fn native_metadata(
    media: Media,
    mut record: Value,
    identifier: u64,
    status: CatalogueStatus,
) -> Result<Value> {
    ensure!(
        id(&record, "mal_id")? == identifier,
        "Tenrai returned a different record"
    );
    ensure!(
        record["title"]
            .as_str()
            .is_some_and(|title| !title.trim().is_empty()),
        "Missing Tenrai title"
    );
    ensure!(
        record.get("approved").is_none_or(Value::is_boolean),
        "Invalid Tenrai approval state"
    );
    ensure!(
        record.get("relations").is_none_or(Value::is_array),
        "Invalid Tenrai relations"
    );
    ensure!(
        record.get("external").is_none_or(Value::is_array),
        "Invalid Tenrai external links"
    );
    for relation in record
        .get_mut("relations")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        ensure!(
            relation["relation"]
                .as_str()
                .is_some_and(|kind| !kind.is_empty()),
            "Invalid Tenrai relation type"
        );
        let entries = relation
            .get_mut("entry")
            .and_then(Value::as_array_mut)
            .context("Missing Tenrai relation entries")?;
        for entry in entries {
            id(entry, "mal_id")?;
            ensure!(
                matches!(entry["type"].as_str(), Some("anime" | "manga")),
                "Invalid Tenrai relation domain"
            );
            entry
                .as_object_mut()
                .context("Invalid Tenrai relation entry")?
                .retain(|field, _| {
                    matches!(field.as_str(), "mal_id" | "type" | "name" | "media_type")
                });
        }
    }
    record["catalogue_status"] = json!(status);
    record
        .as_object_mut()
        .context("Invalid Tenrai detail object")?
        .retain(|field, _| {
            matches!(
                field.as_str(),
                "mal_id"
                    | "catalogue_status"
                    | "approved"
                    | "external"
                    | "title"
                    | "title_english"
                    | "title_japanese"
                    | "title_synonyms"
                    | "titles"
                    | "images"
                    | "type"
                    | "source"
                    | "status"
                    | "year"
                    | "relations"
            ) || match media {
                Media::Anime => {
                    matches!(field.as_str(), "episodes" | "aired" | "duration" | "season")
                }
                Media::Manga => matches!(field.as_str(), "chapters" | "volumes" | "published"),
            }
        });
    Ok(record)
}
