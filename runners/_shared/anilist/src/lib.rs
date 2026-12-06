mod acquisition;
mod airing;
mod client;
mod projection;

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use trakkin_mappings_source::{
    FetchRequest, Mode, ObservedRecord, Page, RefreshPolicy, RequestCounter, Resume, Source,
    SupplementalOutcome,
    http::Http,
    registry::{Attribution, Catalogue, SourceDefinition, numeric_key},
    storage::Entry,
};

const NAMESPACE: &str = "co.anilist";
const CATALOGUE: Catalogue = Catalogue::new("media", &["media"]);
const IDS_PER_PAGE: usize = 50;
const DEFAULT_RECONCILIATION_DAYS: u64 = 180;
const RECONCILIATION_DAYS_ENV: &str = "TRAKKIN_MAPPINGS_SOURCE_ANILIST_RECONCILIATION_DAYS";
const DEFAULT_REFRESH_LIMIT: usize = 10 * IDS_PER_PAGE;
const MAX_REFRESH_LIMIT: usize = 10_000;
const REFRESH_LIMIT_ENV: &str = "TRAKKIN_MAPPINGS_SOURCE_ANILIST_REFRESH_LIMIT";

pub const ANIME: SourceDefinition = SourceDefinition {
    namespace: NAMESPACE,
    icon_url: Some("https://cdn.simpleicons.org/anilist/02A9FF"),
    attribution: Some(Attribution {
        name: "AniList",
        url: "https://anilist.co",
        note: "Data provided by the AniList API.",
    }),
    coordination_key: None,
    domains: CATALOGUE.domains,
    catalogues: &[CATALOGUE],
    open: |catalogue| Media::Anime.open(catalogue),
    record_key: |kind, id| {
        let key = numeric_key(kind, id)?;
        media_id(&key)?;
        Ok(key)
    },
    projection: &Media::Anime,
    projection_id: "anime",
    projection_revision: 1,
};

pub const MANGA: SourceDefinition = SourceDefinition {
    open: |catalogue| Media::Manga.open(catalogue),
    projection: &Media::Manga,
    projection_id: "manga",
    ..ANIME
};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
enum Media {
    Anime,
    Manga,
}

struct AniList {
    media: Media,
    clock: fn() -> i64,
    http: Http,
    endpoint: String,
    checkpoint: Checkpoint,
    refresh_limit: usize,
    reconciliation_days: u64,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    after: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rolling: Option<RollingState>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RollingState {
    after: u64,
    completed_at: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RollingCursor {
    rolling: CatalogueCursor,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CatalogueCursor {
    after: u64,
    through: u64,
}

impl Media {
    fn open(self, catalogue: Catalogue) -> Result<Box<dyn Source>> {
        ensure!(catalogue == CATALOGUE, "Invalid AniList catalogue");
        Ok(Box::new(AniList::new(self)?))
    }
}

impl AniList {
    fn new(media: Media) -> Result<Self> {
        let mut provider = Self::with_endpoint_and_interval(
            media,
            "https://graphql.anilist.co",
            Duration::from_secs(2),
        )?;
        match std::env::var(RECONCILIATION_DAYS_ENV) {
            Ok(value) => {
                provider = provider.with_reconciliation_days(
                    value
                        .parse()
                        .with_context(|| format!("Invalid {RECONCILIATION_DAYS_ENV}"))?,
                )?;
            }
            Err(std::env::VarError::NotPresent) => {}
            Err(error) => {
                return Err(error).with_context(|| format!("Invalid {RECONCILIATION_DAYS_ENV}"));
            }
        }
        match std::env::var(REFRESH_LIMIT_ENV) {
            Ok(value) => {
                let limit = value
                    .parse()
                    .with_context(|| format!("Invalid {REFRESH_LIMIT_ENV}"))?;
                provider.with_refresh_limit(limit)
            }
            Err(std::env::VarError::NotPresent) => Ok(provider),
            Err(error) => Err(error).with_context(|| format!("Invalid {REFRESH_LIMIT_ENV}")),
        }
    }

    fn with_reconciliation_days(mut self, days: u64) -> Result<Self> {
        ensure!(
            (1..=3650).contains(&days),
            "{RECONCILIATION_DAYS_ENV} must be between 1 and 3650 days"
        );
        self.reconciliation_days = days;
        Ok(self)
    }

    fn with_refresh_limit(mut self, limit: usize) -> Result<Self> {
        ensure!(
            (1..=MAX_REFRESH_LIMIT).contains(&limit),
            "{REFRESH_LIMIT_ENV} must be between 1 and {MAX_REFRESH_LIMIT} records per run"
        );
        self.refresh_limit = limit;
        Ok(self)
    }

    fn with_endpoint_and_interval(
        media: Media,
        endpoint: &str,
        interval: Duration,
    ) -> Result<Self> {
        Ok(Self {
            media,
            clock: || chrono::Utc::now().timestamp(),
            http: Http::new(interval)?,
            endpoint: endpoint.into(),
            checkpoint: Checkpoint::default(),
            refresh_limit: DEFAULT_REFRESH_LIMIT,
            reconciliation_days: DEFAULT_RECONCILIATION_DAYS,
        })
    }

    #[cfg(test)]
    fn with_clock(mut self, clock: fn() -> i64) -> Self {
        self.clock = clock;
        self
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
            checkpoint.after <= i32::MAX as u64
                && checkpoint
                    .rolling
                    .as_ref()
                    .is_none_or(|state| state.after <= checkpoint.after && state.completed_at >= 0),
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
        let page = self.catalogue_page(cursor)?;
        if page.next.is_none() {
            self.checkpoint.rolling = Some(RollingState {
                after: 0,
                completed_at: until,
            });
        }
        Ok(page)
    }

    fn flat_refresh_limit(&self) -> usize {
        self.refresh_limit
    }

    fn record_refresh_policy(&self, _key: &str, payload: &Value) -> RefreshPolicy {
        Self::refresh(payload)
    }

    fn prepare_record_observation(
        &self,
        key: &str,
        payload: &Value,
        previous: Option<&Entry>,
        metadata: &mut Value,
    ) -> (RefreshPolicy, SupplementalOutcome) {
        let refresh = self.record_refresh_policy(key, payload);
        if self.media == Media::Anime
            && payload["status"] == "RELEASING"
            && payload["type"] == "ANIME"
        {
            return airing::prepare(refresh, payload, previous, metadata);
        }
        (refresh, SupplementalOutcome::None)
    }

    fn same_primary_payload(&self, previous: &Value, current: &Value) -> bool {
        if self.media == Media::Manga {
            return previous == current;
        }
        let (Some(previous), Some(current)) = (previous.as_object(), current.as_object()) else {
            return false;
        };
        let primary_size = |record: &serde_json::Map<String, Value>| {
            record.len() - usize::from(record.contains_key("airingSchedule"))
        };
        primary_size(previous) == primary_size(current)
            && previous
                .iter()
                .all(|(key, value)| key == "airingSchedule" || current.get(key) == Some(value))
    }

    fn fetch_batch_size(&self) -> usize {
        IDS_PER_PAGE
    }

    fn fetch(&mut self, requests: &[FetchRequest]) -> Result<Vec<Option<ObservedRecord>>> {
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
