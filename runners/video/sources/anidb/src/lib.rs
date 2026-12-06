mod anime;
mod dump;
mod episode;
mod placements;
mod projection;

use std::{io::BufReader, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use trakkin_mappings_source::{
    Discovered, FetchRequest, Mode, ObservedRecord, Page, RequestCounter, Resume, Source,
    http::{FileExport, Http},
    inventory::{
        DurableInventory, InventoryDiscovery, InventoryDiscoveryRequest, InventoryPageRequest,
    },
    registry::{Attribution, Catalogue, SourceDefinition, numeric_key},
};

const DUMP_URL: &str = "https://static.animap.id/anidb_dump.zip";
const MAX_DOWNLOAD_BYTES: u64 = 384 * 1024 * 1024;
const PAGE_SIZE: usize = 500;
const ANIME: Catalogue = Catalogue::new("anime", &["anime", "episode"]);

pub const DEFINITION: SourceDefinition = SourceDefinition {
    namespace: "net.anidb",
    icon_url: Some("https://cdn.anidb.net/css/assets/images/touch/apple-touch-icon.png"),
    attribution: Some(Attribution {
        name: "AniDB",
        url: "https://anidb.net",
        note: "Data sourced from the AniDB dump hosted by animap.id.",
    }),
    coordination_key: None,
    domains: ANIME.domains,
    catalogues: &[ANIME],
    open: |_| Ok(Box::new(AniDB::with_endpoint(DUMP_URL)?)),
    record_key: numeric_key,
    projection: &projection::NativeProjection,
    projection_id: "anime",
    projection_revision: 1,
};

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    etag: Option<String>,
    counts: Option<dump::Counts>,
}

pub struct AniDB {
    http: Http,
    endpoint: String,
    checkpoint: Checkpoint,
}

impl AniDB {
    pub fn with_endpoint(endpoint: &str) -> Result<Self> {
        Ok(Self {
            http: Http::new(Duration::ZERO)?,
            endpoint: endpoint.into(),
            checkpoint: Checkpoint::default(),
        })
    }

    fn download(&self, mode: Mode) -> Result<FileExport> {
        let etag = match mode {
            Mode::Full => None,
            Mode::Incremental => self.checkpoint.etag.as_deref(),
        };
        self.http
            .file_export(
                "anidb_dump.zip",
                self.http.client.get(&self.endpoint),
                MAX_DOWNLOAD_BYTES,
                etag,
            )
            .context("Download AniDB dump")
    }

    fn page(&self, inventory: &mut dyn DurableInventory, after: Option<&str>) -> Result<Page> {
        let mut rows = Vec::new();
        let mut after = after;
        for &domain in ANIME.domains {
            if after.is_some_and(|key| self.record_domain(key) != Some(domain)) {
                continue;
            }
            rows.extend(inventory.page(InventoryPageRequest {
                domain,
                after: after.take(),
                limit: PAGE_SIZE + 1 - rows.len(),
            })?);
            if rows.len() > PAGE_SIZE {
                break;
            }
        }
        let next = (rows.len() > PAGE_SIZE).then(|| json!(rows[PAGE_SIZE - 1].key));
        let mut changes = Vec::with_capacity(rows.len());
        for row in rows.into_iter().take(PAGE_SIZE) {
            let mut change = match (row.inline_payload, row.reason.as_deref()) {
                (None, Some("inventory_absent")) => self.absence(row.key),
                (Some(payload), _) => Discovered::observe(row.key, payload),
                _ => bail!("Missing AniDB payload for {}", row.key),
            };
            change.reason = row.reason;
            changes.push(change);
        }
        Ok(Page {
            changes,
            next,
            ..Page::default()
        })
    }
}

impl Source for AniDB {
    fn source(&self) -> &'static str {
        DEFINITION.namespace
    }

    fn record_domain<'a>(&self, key: &'a str) -> Option<&'a str> {
        DEFINITION.key_parts(key).ok().map(|(domain, _)| domain)
    }

    fn replication_catalogue(&self) -> Option<Catalogue> {
        Some(ANIME)
    }

    fn request_counter(&self) -> Option<RequestCounter> {
        Some(self.http.requests.clone())
    }

    fn resume(&self, _: Mode) -> Resume {
        Resume::Cursor
    }

    fn checkpoint_on_restart(&self, mut committed: Value) -> Value {
        if let Some(fields) = committed.as_object_mut() {
            fields.remove("etag");
        }
        committed
    }

    fn restore(&mut self, checkpoint: &Value) -> Result<()> {
        self.checkpoint = if checkpoint.is_null() {
            Checkpoint::default()
        } else {
            serde_json::from_value(checkpoint.clone()).context("Invalid AniDB checkpoint")?
        };
        Ok(())
    }

    fn checkpoint(&self) -> Value {
        json!(self.checkpoint)
    }

    fn record_metadata(&self, key: &str, payload: &Value) -> Option<Value> {
        if key.starts_with("episode:")
            && let Some(id) = payload["anime_id"].as_u64()
        {
            return Some(json!({"parent":format!("anime:{id}")}));
        }
        Some(json!({}))
    }

    fn inventory_discovery(&mut self) -> Option<&mut dyn InventoryDiscovery> {
        Some(self)
    }

    fn discover(&mut self, _: Mode, _: Option<i64>, _: &Value, _: i64) -> Result<Page> {
        bail!("AniDB discovery requires a durable source inventory")
    }

    fn absence(&self, key: String) -> Discovered {
        Discovered::absent(key, json!({"reason":"dump_absent"}))
    }

    fn fetch(&mut self, _: &[FetchRequest]) -> Result<Vec<Option<ObservedRecord>>> {
        bail!("AniDB records are supplied inline by the dump")
    }
}

impl InventoryDiscovery for AniDB {
    fn discover_inventory(
        &mut self,
        request: InventoryDiscoveryRequest<'_>,
        inventory: &mut dyn DurableInventory,
    ) -> Result<Page> {
        let ready = inventory.ready(ANIME.root)?;
        if !request.cursor.is_null() {
            let key = request
                .cursor
                .as_str()
                .context("Invalid AniDB inventory cursor")?;
            DEFINITION
                .key_parts(key)
                .context("Invalid AniDB inventory cursor")?;
            ensure!(ready, "Saved AniDB inventory is missing");
            return self.page(inventory, Some(key));
        }
        if ready {
            self.checkpoint.etag = None;
        } else {
            let FileExport::Downloaded { file, etag } = self.download(request.mode)? else {
                return Ok(Page::default());
            };
            let snapshot = dump::Snapshot::read(BufReader::new(file))?;
            let counts = snapshot.counts;
            snapshot.stage(inventory, request.mode, self.checkpoint.counts)?;
            self.checkpoint = Checkpoint {
                etag,
                counts: Some(counts),
            };
        }
        self.page(inventory, None)
    }
}

#[cfg(test)]
mod tests;
