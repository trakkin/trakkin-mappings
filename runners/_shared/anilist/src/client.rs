use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use trakkin_mappings_source::http::{array, id};

use crate::{AniList, IDS_PER_PAGE, Media};

#[derive(Debug, thiserror::Error)]
#[error("AniList query complexity limit")]
pub(super) struct QueryComplexity;

impl AniList {
    pub(super) fn query(
        &mut self,
        operation: &str,
        query: &str,
        variables: Value,
        missing_media: bool,
    ) -> Result<Value> {
        let request = self
            .http
            .client
            .post(&self.endpoint)
            .json(&json!({"operationName":operation,"query":query,"variables":variables}));
        let (status, result) =
            self.http
                .json_response(&format!("POST GraphQL {operation}"), request, &[400])?;
        let status = reqwest::StatusCode::from_u16(status)?;
        if (status.is_success() || status.as_u16() == 400)
            && result["errors"].as_array().is_some_and(|errors| {
                !errors.is_empty()
                    && errors.iter().all(|error| {
                        error["message"].as_str().is_some_and(|message| {
                            let message = message.to_ascii_lowercase();
                            message.contains("query is too complex")
                                || message.contains("max query complexity")
                                || (message.contains("query complexity")
                                    && message.contains("exceed"))
                        })
                    })
            })
        {
            return Err(QueryComplexity.into());
        }
        if missing_media
            && status.as_u16() == 404
            && result["data"].get("Media").is_some_and(Value::is_null)
            && result["errors"].as_array().is_some_and(|errors| {
                !errors.is_empty() && errors.iter().all(|error| error["status"] == 404)
            })
        {
            return Ok(result["data"].clone());
        }
        ensure!(status.is_success(), "AniList GraphQL request failed");
        ensure!(
            result.get("errors").is_none(),
            "AniList GraphQL errors (body suppressed)"
        );
        result.get("data").cloned().context("Missing AniList data")
    }

    pub(super) fn media_page(&mut self, ids: &[u64]) -> Result<BTreeMap<u64, Value>> {
        let response = self.query(
            "MediaBatch",
            concat!(
                include_str!("queries/media_batch.graphql"),
                "\n",
                include_str!("queries/media_fields.graphql")
            ),
            json!({"type":self.media,"anime":self.media == Media::Anime,"ids":ids}),
            false,
        )?;
        let page = &response["Page"];
        let media = array(page, "media")?;
        let has_next = page["pageInfo"]["hasNextPage"]
            .as_bool()
            .context("Missing AniList media pageInfo")?;
        ensure!(
            media.len() <= IDS_PER_PAGE,
            "AniList media page exceeds limit"
        );
        ensure!(
            !has_next || media.len() == IDS_PER_PAGE,
            "Incomplete AniList media page with successor"
        );
        let mut records = BTreeMap::new();
        let mut previous = 0;
        for record in media {
            let media_id = id(record, "id")?;
            ensure!(
                ids.contains(&media_id),
                "AniList returned an unrequested record"
            );
            ensure!(
                media_id > previous,
                "AniList media IDs are not strictly ordered"
            );
            previous = media_id;
            records.insert(media_id, record.clone());
        }
        Ok(records)
    }

    pub(super) fn latest_id(&mut self) -> Result<u64> {
        let response = self.query(
            "LatestId",
            include_str!("queries/latest_id.graphql"),
            json!({"type":self.media}),
            false,
        )?;
        let record = response.get("Media").context("Missing AniList latest ID")?;
        let latest = if record.is_null() {
            0
        } else {
            id(record, "id")?
        };
        ensure!(latest <= i32::MAX as u64, "Invalid AniList latest ID");
        Ok(latest)
    }

    pub(super) fn fetch_record(&mut self, media_id: u64) -> Result<Option<Value>> {
        let response = self.query(
            "MediaDetail",
            concat!(
                include_str!("queries/media_detail.graphql"),
                "\n",
                include_str!("queries/media_fields.graphql")
            ),
            json!({"type":self.media,"anime":self.media == Media::Anime,"id":media_id}),
            true,
        )?;
        let record = response
            .get("Media")
            .context("Missing AniList Media field")?;
        if record.is_null() {
            return Ok(None);
        }
        ensure!(
            id(record, "id")? == media_id,
            "AniList returned a different record"
        );
        Ok(Some(record.clone()))
    }
}
