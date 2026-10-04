mod acquisition;
mod airing;
mod client;
mod projection;

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use trakkin_mappings_source::{
    FetchRequest, Mode, Page, RequestCounter, Resume, Source,
    http::Http,
    registry::{Attribution, Catalogue, SourceDefinition, numeric_key},
};

const NAMESPACE: &str = "co.anilist";
const CATALOGUE: Catalogue = Catalogue::new("media", &["media"]);
const IDS_PER_PAGE: usize = 50;

pub const ANIME: SourceDefinition = SourceDefinition {
    namespace: NAMESPACE,
    icon_url: Some("https://cdn.simpleicons.org/anilist/02A9FF"),
    attribution: Some(Attribution {
        name: "AniList",
        url: "https://anilist.co",
        note: "Data provided by the AniList API.",
    }),
    domains: CATALOGUE.domains,
    catalogues: &[CATALOGUE],
    open: |catalogue| {
        ensure!(catalogue == CATALOGUE, "Invalid AniList catalogue");
        Ok(Box::new(AniList::new()?))
    },
    record_key: |kind, id| {
        let key = numeric_key(kind, id)?;
        media_id(&key)?;
        Ok(key)
    },
    projection: &projection::NativeProjection,
    projection_id: "anime",
    projection_revision: 1,
};

struct AniList {
    http: Http,
    endpoint: String,
    checkpoint: Checkpoint,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    after: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CatalogueCursor {
    after: u64,
    through: u64,
}

impl AniList {
    fn new() -> Result<Self> {
        Self::with_endpoint_and_interval("https://graphql.anilist.co", Duration::from_secs(2))
    }

    fn with_endpoint_and_interval(endpoint: &str, interval: Duration) -> Result<Self> {
        Ok(Self {
            http: Http::new(interval)?,
            endpoint: endpoint.into(),
            checkpoint: Checkpoint::default(),
        })
    }
}

impl Source for AniList {
    fn record_domain<'a>(&self, key: &'a str) -> Option<&'a str> {
        media_id(key).ok().map(|_| CATALOGUE.root)
    }

    fn required_catalogue_domains(&self) -> Vec<&str> {
        CATALOGUE.domains.to_vec()
    }

    fn source(&self) -> &'static str {
        NAMESPACE
    }

    fn replication_catalogue(&self) -> Option<Catalogue> {
        Some(CATALOGUE)
    }

    fn request_counter(&self) -> Option<RequestCounter> {
        Some(self.http.requests.clone())
    }

    fn resume(&self, _: Mode) -> Resume {
        Resume::Cursor
    }

    fn restore(&mut self, checkpoint: &Value) -> Result<()> {
        let checkpoint: Checkpoint = if checkpoint.is_null() {
            Checkpoint::default()
        } else {
            serde_json::from_value(checkpoint.clone()).context("Invalid AniList checkpoint")?
        };
        ensure!(
            checkpoint.after <= i32::MAX as u64,
            "Invalid AniList checkpoint"
        );
        self.checkpoint = checkpoint;
        Ok(())
    }

    fn checkpoint(&self) -> Value {
        json!(self.checkpoint)
    }

    fn discover(
        &mut self,
        mode: Mode,
        watermark: Option<i64>,
        cursor: &Value,
        until: i64,
    ) -> Result<Page> {
        if mode == Mode::Incremental {
            return self.changes(
                watermark.context("Missing AniList watermark")?,
                cursor,
                until,
            );
        }
        self.catalogue_page(cursor)
    }

    fn fetch_batch_size(&self) -> usize {
        IDS_PER_PAGE
    }

    fn fetch(&mut self, requests: &[FetchRequest]) -> Result<Vec<Option<Value>>> {
        self.fetch_media(requests)
    }
}

fn media_id(key: &str) -> Result<u64> {
    let media_id = key
        .strip_prefix("media:")
        .context("Invalid AniList key")?
        .parse::<u64>()?;
    ensure!(
        media_id > 0 && media_id <= i32::MAX as u64,
        "Invalid AniList ID"
    );
    ensure!(key == format!("media:{media_id}"), "Invalid AniList key");
    Ok(media_id)
}

#[cfg(test)]
mod tests;
