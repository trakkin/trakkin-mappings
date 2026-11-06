use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use trakkin_mappings_source::{
    Discovered, Mode, Page, content_hash,
    http::{array, id},
    inventory::{
        DurableInventory, InventoryDiscovery, InventoryDiscoveryRequest, InventoryEntry,
        InventoryPageRequest, InventoryStage, MissingRecords,
    },
};

use crate::{MyAnimeList, details::native_metadata, parse_key};

const UPDATE_OVERLAP_SECONDS: i64 = 7 * 86_400;
const PAGE_SIZE: usize = 500;
const MAX_ARCHIVE_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Copy, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum CatalogueStatus {
    Active,
    Unapproved,
    Denied,
    Deleted,
}

struct InventorySnapshot {
    live: BTreeMap<u64, CatalogueStatus>,
    updated: BTreeSet<u64>,
    archives: BTreeMap<u64, Value>,
}

impl CatalogueStatus {
    pub(super) fn from_approval(record: &Value) -> Result<Self> {
        match record["approved"].as_bool() {
            Some(true) => Ok(Self::Active),
            Some(false) => Ok(Self::Unapproved),
            None => anyhow::bail!("Missing or invalid Tenrai approval state"),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Unapproved => "unapproved",
            Self::Denied => "denied",
            Self::Deleted => "deleted",
        }
    }
}

impl InventorySnapshot {
    fn stage(
        self,
        inventory: &mut dyn DurableInventory,
        domain: &str,
        mode: Mode,
        until: i64,
    ) -> Result<()> {
        let Self {
            live,
            updated,
            mut archives,
        } = self;
        let keys: BTreeSet<_> = live
            .keys()
            .chain(&updated)
            .chain(archives.keys())
            .copied()
            .collect();
        let conflicts: BTreeSet<_> = archives
            .keys()
            .filter(|id| live.contains_key(id) || updated.contains(id))
            .copied()
            .collect();
        inventory.stage(InventoryStage {
            domains: &[domain],
            entries: &mut keys.into_iter().map(|id| {
                Ok(InventoryEntry {
                    key: format!("{domain}:{id}"),
                    reason: None,
                    inline_payload: if conflicts.contains(&id) {
                        None
                    } else {
                        archives.remove(&id)
                    },
                })
            }),
            should_acquire: &|entry, local| {
                let identifier = parse_key(&entry.key, domain)?;
                if mode == Mode::Full {
                    return Ok(Some("catalogue"));
                }
                let Some(local) = local.filter(|entry| !entry.deleted) else {
                    return Ok(Some("new_record"));
                };
                if conflicts.contains(&identifier) {
                    return Ok(Some("archive_conflict"));
                }
                if updated.contains(&identifier) {
                    return Ok(Some("updated_id"));
                }
                if let Some(archive) = &entry.inline_payload {
                    return Ok(
                        (local.metadata["catalogue_status"] != archive["catalogue_status"]
                            || local.hash != content_hash(archive)?)
                        .then_some("archive_changed"),
                    );
                }
                let status = live
                    .get(&identifier)
                    .context("Missing Tenrai live inventory state")?;
                if local.metadata["catalogue_status"].as_str() != Some(status.as_str()) {
                    return Ok(Some("approval_changed"));
                }
                Ok(local
                    .refresh_after
                    .is_some_and(|deadline| deadline <= until)
                    .then_some("scheduled_refresh"))
            },
            missing: MissingRecords::Verify,
        })
    }
}

impl MyAnimeList {
    async fn inventory_rows(&self, domain: &str, query: &[(&str, &str)]) -> Result<Vec<Value>> {
        let mut response = self
            .http
            .json(
                &format!("GET /{domain}/ids"),
                self.http
                    .client
                    .get(self.endpoint.join(&format!("{domain}/ids"))?)
                    .header("X-Server-Key", self.server_key.clone())
                    .query(query),
            )
            .await?;
        let rows = response["data"]
            .as_array_mut()
            .map(std::mem::take)
            .context("Missing Tenrai ID inventory")?;
        ensure!(
            response["total"].as_u64() == Some(rows.len() as u64),
            "Incomplete Tenrai ID inventory"
        );
        Ok(rows)
    }

    async fn live_inventory(&self, domain: &str) -> Result<BTreeMap<u64, CatalogueStatus>> {
        let rows = self
            .inventory_rows(domain, &[("unapproved", "true"), ("include", "approved")])
            .await?;
        let mut live = BTreeMap::new();
        for row in rows {
            let identifier = id(&row, "mal_id")?;
            let status = CatalogueStatus::from_approval(&row)?;
            ensure!(
                live.insert(identifier, status).is_none(),
                "Duplicate Tenrai catalogue ID"
            );
        }
        ensure!(
            live.values()
                .any(|status| *status == CatalogueStatus::Active),
            "Refusing a Tenrai catalogue without approved entries"
        );
        Ok(live)
    }

    async fn updated_ids(&self, domain: &str, since: i64) -> Result<BTreeSet<u64>> {
        let rows = self
            .inventory_rows(domain, &[("updated_at", &since.to_string())])
            .await?;
        let mut identifiers = BTreeSet::new();
        for row in rows {
            let identifier = row
                .as_u64()
                .filter(|id| *id > 0)
                .context("Invalid Tenrai updated ID")?;
            ensure!(
                identifiers.insert(identifier),
                "Duplicate Tenrai updated ID"
            );
        }
        Ok(identifiers)
    }

    async fn archives(&self, domain: &str) -> Result<BTreeMap<u64, Value>> {
        let mut records = BTreeMap::new();
        let mut remaining = MAX_ARCHIVE_BYTES;
        for status in [CatalogueStatus::Denied, CatalogueStatus::Deleted] {
            let mut count = 0;
            let mut total = None;
            for page in 1..=20_000 {
                let response = self
                    .http
                    .json(
                        &format!("GET /{domain}/{}", status.as_str()),
                        self.http
                            .client
                            .get(
                                self.endpoint
                                    .join(&format!("{domain}/{}", status.as_str()))?,
                            )
                            .header("X-Server-Key", self.server_key.clone())
                            .query(&[("page", page), ("limit", 100)]),
                    )
                    .await?;
                let pagination = &response["pagination"];
                let declared = pagination["items"]["total"]
                    .as_u64()
                    .context("Missing Tenrai archive total")?;
                ensure!(
                    total.is_none_or(|total| total == declared),
                    "Tenrai archive changed while paging"
                );
                total = Some(declared);
                ensure!(
                    pagination["current_page"].as_u64() == Some(page),
                    "Invalid Tenrai archive page"
                );
                let entries = array(&response, "data")?;
                ensure!(entries.len() <= 100, "Invalid Tenrai archive page size");
                let more = pagination["has_next_page"]
                    .as_bool()
                    .context("Missing Tenrai archive pagination")?;
                for entry in entries {
                    let identifier = id(entry, "mal_id")?;
                    let record = native_metadata(self.media, entry.clone(), identifier, status)?;
                    remaining = remaining
                        .checked_sub(record.to_string().len())
                        .context("Tenrai archive exceeds the aggregate byte limit")?;
                    ensure!(
                        records.insert(identifier, record).is_none(),
                        "Conflicting or duplicate Tenrai archive ID"
                    );
                }
                count += entries.len() as u64;
                ensure!(count <= declared, "Invalid Tenrai archive total");
                if !more {
                    ensure!(count == declared, "Incomplete Tenrai archive");
                    break;
                }
                ensure!(
                    !entries.is_empty() && page < 20_000,
                    "Incomplete Tenrai archive pagination"
                );
            }
        }
        Ok(records)
    }

    async fn inventory_contents(
        &self,
        domain: &str,
        mode: Mode,
        watermark: Option<i64>,
    ) -> Result<InventorySnapshot> {
        let live = self.live_inventory(domain).await?;
        let archives = self.archives(domain).await?;
        let updated = if mode == Mode::Incremental {
            let changed_since = watermark
                .unwrap_or(0)
                .saturating_sub(UPDATE_OVERLAP_SECONDS)
                .max(0);
            self.updated_ids(domain, changed_since).await?
        } else {
            BTreeSet::new()
        };
        Ok(InventorySnapshot {
            live,
            updated,
            archives,
        })
    }
}

impl InventoryDiscovery for MyAnimeList {
    fn discover_inventory(
        &mut self,
        request: InventoryDiscoveryRequest<'_>,
        inventory: &mut dyn DurableInventory,
    ) -> Result<Page> {
        let InventoryDiscoveryRequest {
            mode,
            watermark,
            cursor,
            until,
        } = request;
        ensure!(
            until >= 0 && watermark.is_none_or(|head| (0..=until).contains(&head)),
            "Invalid Tenrai acquisition timestamp"
        );
        let domain = self.media.domain();
        let after = if cursor.is_null() {
            None
        } else {
            let key = cursor.as_str().context("Invalid saved Tenrai cursor")?;
            parse_key(key, domain).context("Invalid saved Tenrai cursor")?;
            Some(key)
        };
        if !inventory.ready(domain)? {
            ensure!(after.is_none(), "Saved Tenrai inventory is missing");
            let snapshot = self
                .runtime
                .block_on(self.inventory_contents(domain, mode, watermark))?;
            snapshot.stage(inventory, domain, mode, until)?;
        }
        let rows = inventory.page(InventoryPageRequest {
            domain,
            after,
            limit: PAGE_SIZE + 1,
        })?;
        let mut changes = Vec::new();
        let more = rows.len() > PAGE_SIZE;
        for InventoryEntry {
            key,
            inline_payload,
            reason,
        } in rows.into_iter().take(PAGE_SIZE)
        {
            let mut change = if let Some(record) = inline_payload {
                Discovered::observe(key, record)
            } else if reason.as_deref() == Some("inventory_absent") {
                Discovered::confirm_absent(key, false)
            } else {
                Discovered::fetch(key)
            };
            change.verification = matches!(
                reason.as_deref(),
                Some("inventory_absent" | "scheduled_refresh")
            );
            change.reason = reason;
            changes.push(change);
        }
        let next = more.then(|| Value::String(changes.last().expect("nonempty page").key().into()));
        Ok(Page {
            changes,
            next,
            ..Page::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use trakkin_mappings_source::{Discovery, Source};

    use super::*;
    use crate::{Media, details::bulk_records};

    const DOMAIN: &str = "anime";

    struct Ready;

    #[derive(Default)]
    struct Missing(Vec<String>);

    impl DurableInventory for Ready {
        fn ready(&mut self, domain: &str) -> Result<bool> {
            assert_eq!(domain, DOMAIN);
            Ok(true)
        }

        fn stage(&mut self, _: InventoryStage<'_>) -> Result<()> {
            panic!("a ready inventory must never be staged again");
        }

        fn page(&mut self, request: InventoryPageRequest<'_>) -> Result<Vec<InventoryEntry>> {
            assert_eq!(request.domain, DOMAIN);
            assert_eq!(request.after, Some("anime:1"));
            Ok(vec![InventoryEntry {
                reason: None,
                key: format!("{DOMAIN}:2"),
                inline_payload: Some(json!({"catalogue_status":"denied","title":"saved"})),
            }])
        }
    }

    impl DurableInventory for Missing {
        fn ready(&mut self, domain: &str) -> Result<bool> {
            self.0.push(domain.into());
            Ok(false)
        }

        fn stage(&mut self, _: InventoryStage<'_>) -> Result<()> {
            panic!("a resumed inventory must never be rebuilt");
        }

        fn page(&mut self, _: InventoryPageRequest<'_>) -> Result<Vec<InventoryEntry>> {
            panic!("a missing or invalid inventory must never be paged");
        }
    }

    #[test]
    #[ignore = "Requires the live Tenrai API and TRAKKIN_MAPPINGS_SOURCE_TENRAI_SERVER_KEY"]
    fn live_inventory_includes_unapproved_titles_available_in_bulk() {
        let key = trakkin_mappings_source::registry::required_env(
            "TRAKKIN_MAPPINGS_SOURCE_TENRAI_SERVER_KEY",
        )
        .unwrap();
        for media in [Media::Anime, Media::Manga] {
            let provider = MyAnimeList::new(&key, media).unwrap();
            let domain = media.domain();
            provider.runtime.block_on(async {
                let live = provider.live_inventory(domain).await.unwrap();
                let unapproved: Vec<_> = live
                    .iter()
                    .filter_map(|(&id, &status)| {
                        (status == CatalogueStatus::Unapproved).then_some(id)
                    })
                    .take(3)
                    .collect();
                assert!(
                    !unapproved.is_empty(),
                    "{domain} catalogue included no unapproved IDs"
                );
                let response = provider.bulk(&unapproved).await.unwrap();
                let details = bulk_records(media, response, &unapproved).unwrap();
                assert!(
                    details
                        .values()
                        .any(|row| row.as_ref().is_some_and(|row| row["approved"] == false))
                );
            });
        }
    }

    #[test]
    fn discover_inventory_resumes_from_persisted_entries_without_network() {
        let mut provider = MyAnimeList::new("fixture", Media::Anime).unwrap();
        let cursor = json!(format!("{DOMAIN}:1"));
        let page = provider
            .inventory_discovery()
            .unwrap()
            .discover_inventory(
                InventoryDiscoveryRequest {
                    mode: Mode::Incremental,
                    watermark: Some(5),
                    cursor: &cursor,
                    until: 10,
                },
                &mut Ready,
            )
            .unwrap();
        assert_eq!(page.changes.len(), 1);
        assert_eq!(page.changes[0].key(), format!("{DOMAIN}:2"));
        assert!(page.next.is_none());
        let Discovery::Observe { payload } = &page.changes[0].action else {
            panic!("Expected archived observation")
        };
        let descriptor = provider
            .record_metadata(&format!("{DOMAIN}:2"), payload)
            .unwrap();
        assert_eq!(descriptor["catalogue_status"], "denied");
        assert_eq!(payload["title"], "saved");
        assert_eq!(provider.request_counter().unwrap().used(), 0);
    }

    #[test]
    fn discover_inventory_rejects_a_missing_resume_snapshot_and_invalid_positions() {
        let mut provider = MyAnimeList::new("fixture", Media::Anime).unwrap();
        let mut inventory = Missing::default();
        for after in ["other:1", "anime:01", "anime:1"] {
            provider
                .discover_inventory(
                    InventoryDiscoveryRequest {
                        mode: Mode::Full,
                        watermark: None,
                        cursor: &json!(after),
                        until: 10,
                    },
                    &mut inventory,
                )
                .unwrap_err();
        }
        assert_eq!(inventory.0, [DOMAIN]);
        assert_eq!(provider.request_counter().unwrap().used(), 0);
    }
}
