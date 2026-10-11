use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::json;
use sqlx::Row;

use super::{
    Entry, PostgresStore,
    session::{Session, Transaction},
};
use crate::inventory::{
    DurableInventory, InventoryClassifier, InventoryEntry, InventoryPageRequest, InventoryStage,
    MissingRecords,
};

struct RunInventory<'a> {
    client: &'a mut Session,
    source: &'a str,
    scope: &'a str,
    domains: &'a [String],
    run: &'a str,
}

#[derive(Serialize)]
struct WorkRow<'a> {
    key: &'a str,
    dirty: bool,
    inline_payload: Option<String>,
    reason: Option<&'static str>,
}

impl RunInventory<'_> {
    fn check_domain(&self, domain: &str) -> Result<()> {
        ensure!(
            self.domains.iter().any(|selected| selected == domain),
            "Unselected inventory domain"
        );
        Ok(())
    }
}

impl PostgresStore {
    pub fn run_inventory<'a>(&'a mut self, run: &'a str) -> Result<impl DurableInventory + 'a> {
        ensure!(self.locked, "Source writer lock required for inventory");
        ensure!(!run.is_empty(), "Inventory requires a run");
        Ok(RunInventory {
            client: &mut self.client,
            source: &self.source,
            scope: &self.scope,
            domains: &self.domains,
            run,
        })
    }
}

impl DurableInventory for RunInventory<'_> {
    fn ready(&mut self, domain: &str) -> Result<bool> {
        self.check_domain(domain)?;
        Ok(self
            .client
            .query_one(
                "SELECT EXISTS(SELECT 1 FROM ingestion.discovery_inventory
                 WHERE source=$1 AND scope=$2 AND run=$3 AND domain=$4 AND key='')",
                &[&self.source, &self.scope, &self.run, &domain],
            )?
            .try_get(0)?)
    }

    fn stage(&mut self, stage: InventoryStage<'_>) -> Result<()> {
        let InventoryStage {
            domains,
            entries,
            should_acquire,
            missing,
        } = stage;
        ensure!(!domains.is_empty(), "Inventory requires a domain");
        for domain in domains {
            self.check_domain(domain)?;
        }
        let mut tx = self.client.transaction()?;
        discard_obsolete(&mut tx, self.source, self.scope, self.run)?;

        let mut batch = Vec::with_capacity(500);
        for entry in entries {
            let entry = entry?;
            ensure!(
                domains
                    .iter()
                    .any(|domain| inventory_key(&entry.key, domain)),
                "Inventory key outside its domain"
            );
            batch.push(entry);
            if batch.len() == 500 {
                insert_inventory(
                    &mut tx,
                    self.source,
                    self.scope,
                    self.run,
                    &batch,
                    should_acquire,
                )?;
                batch.clear();
            }
        }
        if !batch.is_empty() {
            insert_inventory(
                &mut tx,
                self.source,
                self.scope,
                self.run,
                &batch,
                should_acquire,
            )?;
        }
        for &domain in domains {
            if !matches!(missing, MissingRecords::Ignore) {
                let absent = tx.execute(
                    "INSERT INTO ingestion.discovery_inventory(source,scope,run,domain,key,dirty,reason)
                     SELECT $1,$2,$3,$4,r.key,true,'inventory_absent' FROM ingestion.records r
                     WHERE r.source=$1 AND r.domain=$4 AND NOT r.deleted
                       AND NOT EXISTS (SELECT 1 FROM ingestion.discovery_inventory i
                           WHERE i.source=$1 AND i.scope=$2 AND i.run=$3 AND i.domain=$4 AND i.key=r.key)",
                    &[&self.source, &self.scope, &self.run, &domain],
                )?;
                if absent > 0
                    && let MissingRecords::Reconcile(validate) = missing
                {
                    let live: i64 = tx.query_one(
                        "SELECT count(*) FROM ingestion.records WHERE source=$1 AND domain=$2 AND NOT deleted",
                        &[&self.source, &domain],
                    )?.try_get(0)?;
                    validate(domain, live.try_into()?, absent.try_into()?)?;
                }
            }
            publish_inventory(&mut tx, self.source, self.scope, self.run, domain)?;
        }
        tx.commit()
    }

    fn stage_membership(
        &mut self,
        domain: &str,
        keys: &mut dyn Iterator<Item = Result<String>>,
        mode: crate::Mode,
    ) -> Result<()> {
        self.check_domain(domain)?;
        let mut tx = self.client.transaction()?;
        discard_obsolete(&mut tx, self.source, self.scope, self.run)?;
        tx.execute(
            "CREATE TEMP TABLE inventory_members (key text PRIMARY KEY) ON COMMIT DROP",
            &[],
        )?;
        let mut batch = Vec::with_capacity(16_384);
        let mut nonempty = false;
        for key in keys {
            let key = key?;
            ensure!(
                inventory_key(&key, domain),
                "Inventory key outside its domain"
            );
            nonempty = true;
            batch.push(key);
            if batch.len() == batch.capacity() {
                insert_members(&mut tx, &batch)?;
                batch.clear();
            }
        }
        ensure!(nonempty, "Refusing to compare an empty inventory");
        if !batch.is_empty() {
            insert_members(&mut tx, &batch)?;
        }
        tx.execute("ANALYZE pg_temp.inventory_members", &[])?;
        tx.execute(
            "INSERT INTO ingestion.discovery_inventory(source,scope,run,domain,key,dirty,reason)
             SELECT $1,$2,$3,$4,diff.key,true,diff.reason FROM (
                SELECT member.key,NULL::text AS reason FROM pg_temp.inventory_members member
                LEFT JOIN ingestion.records record ON record.source=$1 AND record.key=member.key
                WHERE $5 OR record.key IS NULL OR (record.deleted AND record.seen_run IS DISTINCT FROM $3)
                UNION ALL
                SELECT record.key,'inventory_absent' FROM ingestion.records record
                WHERE NOT $5 AND record.source=$1 AND record.domain=$4 AND NOT record.deleted
                    AND record.seen_run IS DISTINCT FROM $3
                    AND NOT EXISTS (SELECT 1 FROM pg_temp.inventory_members member WHERE member.key=record.key)
             ) diff",
            &[&self.source, &self.scope, &self.run, &domain, &(mode == crate::Mode::Full)],
        )?;
        publish_inventory(&mut tx, self.source, self.scope, self.run, domain)?;
        tx.commit()
    }

    fn page(&mut self, request: InventoryPageRequest<'_>) -> Result<Vec<InventoryEntry>> {
        let InventoryPageRequest {
            domain,
            after,
            limit,
        } = request;
        self.check_domain(domain)?;
        ensure!((1..=1000).contains(&limit), "Invalid inventory page limit");
        let after = after.unwrap_or_default();
        self.client
            .query(
                "SELECT key,inline_payload,reason FROM ingestion.discovery_inventory
                 WHERE source=$1 AND scope=$2 AND run=$3 AND domain=$4 AND dirty AND key>$5
                 ORDER BY key LIMIT $6",
                &[
                    &self.source,
                    &self.scope,
                    &self.run,
                    &domain,
                    &after,
                    &(limit as i64),
                ],
            )?
            .into_iter()
            .map(|row| {
                let payload: Option<&str> = row.try_get(1)?;
                Ok(InventoryEntry {
                    key: row.try_get(0)?,
                    inline_payload: payload.map(serde_json::from_str).transpose()?,
                    reason: row.try_get(2)?,
                })
            })
            .collect()
    }
}

fn inventory_key(key: &str, domain: &str) -> bool {
    key.split_once(':')
        .is_some_and(|(kind, id)| kind == domain && !id.is_empty())
}

fn discard_obsolete(tx: &mut Transaction<'_>, source: &str, scope: &str, run: &str) -> Result<()> {
    while tx.execute(
        "DELETE FROM ingestion.discovery_inventory WHERE ctid IN (
            SELECT ctid FROM ingestion.discovery_inventory
            WHERE source=$1 AND scope=$2 AND run<>$3 LIMIT 2000
         )",
        &[&source, &scope, &run],
    )? != 0
    {}
    Ok(())
}

fn publish_inventory(
    tx: &mut Transaction<'_>,
    source: &str,
    scope: &str,
    run: &str,
    domain: &str,
) -> Result<()> {
    tx.execute(
        "INSERT INTO ingestion.discovery_inventory(source,scope,run,domain,key,dirty)
         VALUES($1,$2,$3,$4,'',false)",
        &[&source, &scope, &run, &domain],
    )?;
    Ok(())
}

fn insert_members(tx: &mut Transaction<'_>, keys: &[String]) -> Result<()> {
    tx.execute(
        "INSERT INTO pg_temp.inventory_members(key) SELECT unnest($1::text[])
         ON CONFLICT DO NOTHING",
        &[&keys],
    )?;
    Ok(())
}

fn insert_inventory(
    tx: &mut Transaction<'_>,
    source: &str,
    scope: &str,
    run: &str,
    entries: &[InventoryEntry],
    should_acquire: &InventoryClassifier<'_>,
) -> Result<()> {
    let keys: Vec<_> = entries.iter().map(|entry| entry.key.as_str()).collect();
    let local: BTreeMap<String, Entry> = tx
        .query(
            "SELECT key,encode(hash,'hex'),deleted,metadata,seen_run,refresh_after,revision FROM ingestion.current_records
             WHERE source=$1 AND key=ANY($2)",
            &[&source, &keys],
        )?
        .into_iter()
        .map(|row| {
            Ok((
                row.try_get(0)?,
                Entry {
                    hash: row.try_get(1)?,
                    deleted: row.try_get(2)?,
                    metadata: row.try_get(3)?,
                    seen_run: row.try_get(4)?,
                    refresh_after: row.try_get(5)?,
                    revision: row.try_get(6)?,
                },
            ))
        })
        .collect::<Result<_>>()?;
    let rows = entries
        .iter()
        .map(|entry| {
            let reason = should_acquire(entry, local.get(&entry.key))?;
            Ok(WorkRow {
                key: &entry.key,
                dirty: reason.is_some(),
                inline_payload: reason
                    .and(entry.inline_payload.as_ref())
                    .map(ToString::to_string),
                reason,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    tx.execute(
        "INSERT INTO ingestion.discovery_inventory(source,scope,run,domain,key,dirty,inline_payload,reason)
         SELECT $1,$2,$3,split_part(item.key, ':', 1),item.key,item.dirty,item.inline_payload,item.reason
         FROM jsonb_to_recordset($4) item(key text,dirty boolean,inline_payload text,reason text)",
        &[&source, &scope, &run, &json!(rows)],
    )?;
    Ok(())
}
