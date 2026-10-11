use anyhow::Result;
use serde_json::Value;

use crate::{Mode, Page, storage::Entry};

pub struct InventoryDiscoveryRequest<'a> {
    pub mode: Mode,
    pub watermark: Option<i64>,
    pub cursor: &'a Value,
    pub until: i64,
}

pub trait InventoryDiscovery {
    fn discover_inventory(
        &mut self,
        request: InventoryDiscoveryRequest<'_>,
        inventory: &mut dyn DurableInventory,
    ) -> Result<Page>;
}

pub type InventoryClassifier<'a> =
    dyn Fn(&InventoryEntry, Option<&Entry>) -> Result<Option<&'static str>> + 'a;

pub enum MissingRecords<'a> {
    Ignore,
    Verify,
    Reconcile(&'a dyn Fn(&str, usize, usize) -> Result<()>),
}

pub struct InventoryStage<'a> {
    pub domains: &'a [&'a str],
    pub entries: &'a mut dyn Iterator<Item = Result<InventoryEntry>>,
    pub should_acquire: &'a InventoryClassifier<'a>,
    pub missing: MissingRecords<'a>,
}

pub struct InventoryPageRequest<'a> {
    pub domain: &'a str,
    pub after: Option<&'a str>,
    pub limit: usize,
}

pub struct InventoryEntry {
    pub key: String,
    pub inline_payload: Option<Value>,
    pub reason: Option<String>,
}

pub trait DurableInventory {
    fn ready(&mut self, domain: &str) -> Result<bool>;

    fn stage(&mut self, stage: InventoryStage<'_>) -> Result<()>;

    fn stage_membership(
        &mut self,
        _domain: &str,
        _keys: &mut dyn Iterator<Item = Result<String>>,
        _mode: Mode,
    ) -> Result<()> {
        anyhow::bail!("Inventory does not support membership reconciliation")
    }

    fn page(&mut self, request: InventoryPageRequest<'_>) -> Result<Vec<InventoryEntry>>;
}
