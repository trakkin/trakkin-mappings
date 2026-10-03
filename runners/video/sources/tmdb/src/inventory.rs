use std::io::{BufRead, BufReader};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use trakkin_mappings_source::{
    Discovered, Page,
    inventory::{
        DurableInventory, InventoryDiscovery, InventoryDiscoveryRequest, InventoryEntry,
        InventoryPageRequest, InventoryStage, MissingRecords,
    },
};

use crate::Tmdb;

const INVENTORY_PAGE: usize = 1000;

#[derive(Clone, Copy, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum RootDomain {
    Movie,
    Tv,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct InventoryCursor {
    domain: RootDomain,
    after: String,
}

#[derive(Deserialize)]
struct ExportId {
    id: u64,
}

impl RootDomain {
    fn name(self) -> &'static str {
        match self {
            Self::Movie => "movie",
            Self::Tv => "tv",
        }
    }

    fn exports(self) -> [usize; 2] {
        match self {
            Self::Movie => [0, 2],
            Self::Tv => [1, 3],
        }
    }
}

impl Tmdb {
    pub(super) fn inventory_domains(&self) -> impl Iterator<Item = RootDomain> + '_ {
        [RootDomain::Movie, RootDomain::Tv]
            .into_iter()
            .filter(|domain| self.domains.contains(domain.name()))
    }
}

impl InventoryDiscovery for Tmdb {
    fn discover_inventory(
        &mut self,
        request: InventoryDiscoveryRequest<'_>,
        inventory: &mut dyn DurableInventory,
    ) -> Result<Page> {
        let mut domains = self.inventory_domains();
        let InventoryCursor { domain, after } = if request.cursor.is_null() {
            InventoryCursor {
                domain: domains
                    .next()
                    .context("No selected TMDB inventory domain")?,
                after: String::new(),
            }
        } else {
            let cursor: InventoryCursor = serde_json::from_value(request.cursor.clone())
                .context("Invalid TMDB inventory cursor")?;
            ensure!(
                domains.any(|domain| domain == cursor.domain),
                "Unselected TMDB inventory domain"
            );
            cursor
        };
        let name = domain.name();
        if !after.is_empty() {
            let (kind, id) = after
                .split_once(':')
                .context("Invalid TMDB inventory position")?;
            ensure!(
                kind == name,
                "TMDB inventory position belongs to another domain"
            );
            crate::numeric_key(kind, id)?;
        }
        if !inventory.ready(name)? {
            ensure!(after.is_empty(), "Saved TMDB inventory is missing");
            let [regular, adult] = domain.exports();
            let regular = self.download_export(regular, request.until)?;
            let adult = self.download_export(adult, request.until)?;
            let mut entries = export_entries(&regular, name)?.chain(export_entries(&adult, name)?);
            inventory.stage(InventoryStage {
                domains: &[name],
                entries: &mut entries,
                should_acquire: &|_, _| Ok(Some("catalogue")),
                missing: MissingRecords::Ignore,
            })?;
        }
        let rows = inventory.page(InventoryPageRequest {
            domain: name,
            after: (!after.is_empty()).then_some(after.as_str()),
            limit: INVENTORY_PAGE,
        })?;
        let next = if rows.len() == INVENTORY_PAGE {
            Some(InventoryCursor {
                domain,
                after: rows.last().expect("full page has a key").key.clone(),
            })
        } else {
            domains.next().map(|domain| InventoryCursor {
                domain,
                after: String::new(),
            })
        };
        Ok(Page {
            changes: rows
                .into_iter()
                .map(|row| Discovered::fetch(row.key))
                .collect(),
            next: next.map(serde_json::to_value).transpose()?,
            ..Page::default()
        })
    }
}

fn export_entries(
    file: &NamedTempFile,
    domain: &'static str,
) -> Result<impl Iterator<Item = Result<InventoryEntry>>> {
    let mut lines = BufReader::new(file.reopen()?).lines();
    let first = lines.next().context("Refusing an empty TMDB export")??;
    Ok(std::iter::once(Ok(first)).chain(lines).map(move |line| {
        let record: ExportId = serde_json::from_str(&line?).context("Invalid TMDB export ID")?;
        ensure!(record.id > 0, "Invalid TMDB export ID");
        Ok(InventoryEntry {
            key: format!("{domain}:{}", record.id),
            inline_payload: None,
            reason: None,
        })
    }))
}
