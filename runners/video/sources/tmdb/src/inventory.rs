use std::io::{BufRead, BufReader};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use trakkin_mappings_source::{
    Discovered, Mode, Page, Source,
    inventory::{
        DurableInventory, InventoryDiscovery, InventoryDiscoveryRequest, InventoryEntry,
        InventoryPageRequest, InventoryStage, MissingRecords,
    },
};

use crate::{DEFINITION, EXPORTS, Tmdb};

const DOMAIN: &str = "movie";
const INVENTORY_PAGE: usize = 1000;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct InventoryCursor {
    after: String,
}

#[derive(Deserialize)]
struct ExportId {
    id: u64,
}

impl InventoryDiscovery for Tmdb {
    fn discover_inventory(
        &mut self,
        request: InventoryDiscoveryRequest<'_>,
        inventory: &mut dyn DurableInventory,
    ) -> Result<Page> {
        if request.mode == Mode::Incremental {
            return self.discover(
                request.mode,
                request.watermark,
                request.cursor,
                request.until,
            );
        }
        let InventoryCursor { after } = if request.cursor.is_null() {
            InventoryCursor {
                after: String::new(),
            }
        } else {
            serde_json::from_value(request.cursor.clone())
                .context("Invalid TMDB inventory cursor")?
        };
        if !after.is_empty() {
            DEFINITION
                .key_parts(&after)
                .context("Invalid TMDB inventory position")?;
        }
        if !inventory.ready(DOMAIN)? {
            ensure!(after.is_empty(), "Saved TMDB inventory is missing");
            let [regular, adult] = EXPORTS;
            let regular = self.download_export(regular, request.until)?;
            let adult = self.download_export(adult, request.until)?;
            let mut entries = export_entries(&regular)?.chain(export_entries(&adult)?);
            inventory.stage(InventoryStage {
                domains: &[DOMAIN],
                entries: &mut entries,
                should_acquire: &|_, _| Ok(Some("catalogue")),
                missing: MissingRecords::Ignore,
            })?;
        }
        let rows = inventory.page(InventoryPageRequest {
            domain: DOMAIN,
            after: (!after.is_empty()).then_some(after.as_str()),
            limit: INVENTORY_PAGE,
        })?;
        let next = (rows.len() == INVENTORY_PAGE).then(|| InventoryCursor {
            after: rows.last().expect("full page has a key").key.clone(),
        });
        Ok(Page {
            changes: rows
                .into_iter()
                .map(|row| Discovered::fetch(row.key))
                .collect(),
            next: next.map(serde_json::to_value).transpose()?,
        })
    }
}

fn export_entries(file: &NamedTempFile) -> Result<impl Iterator<Item = Result<InventoryEntry>>> {
    let mut lines = BufReader::new(file.reopen()?).lines();
    let first = lines.next().context("Refusing an empty TMDB export")??;
    Ok(std::iter::once(Ok(first)).chain(lines).map(move |line| {
        let record: ExportId = serde_json::from_str(&line?).context("Invalid TMDB export ID")?;
        ensure!(record.id > 0, "Invalid TMDB export ID");
        Ok(InventoryEntry {
            key: format!("{DOMAIN}:{}", record.id),
            inline_payload: None,
            reason: None,
        })
    }))
}
