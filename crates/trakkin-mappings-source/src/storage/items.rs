use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result};
use futures_util::TryStreamExt;
use serde::de::{DeserializeOwned, IntoDeserializer, value::Error as ValueError};
use serde_json::{Map, Value};
use sqlx::{PgConnection, Row, postgres::PgRow, types::Json};

use crate::projection::{Item, ItemRelation, ItemTarget, ItemTitle, Link};

pub(crate) async fn read_items(conn: &mut PgConnection, source: &str) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    let mut index = HashMap::new();
    let mut rows = sqlx::query(
        "SELECT
             key,
             reference,
             kind,
             media_class,
             shape,
             parent,
             first_date::text AS first_date,
             last_date::text AS last_date,
             structure_hash,
             facts
         FROM ingestion.item
         WHERE source = $1",
    )
    .bind(source)
    .fetch(&mut *conn);
    while let Some(row) = rows.try_next().await? {
        index.insert(row.try_get::<String, _>("key")?, items.len());
        items.push(item(&row)?);
    }
    drop(rows);
    attach(
        conn,
        "SELECT key, kind, title, normalized FROM ingestion.item_title
         WHERE source = $1
         ORDER BY key, position",
        source,
        &index,
        &mut items,
        |item, row| {
            item.titles.push(ItemTitle {
                kind: variant(row.try_get("kind")?)?,
                text: row.try_get("title")?,
                normalized: row.try_get("normalized")?,
            });
            Ok(())
        },
    )
    .await?;
    attach(
        conn,
        "SELECT key, target, count, comparable, shape, complete FROM ingestion.item_target
         WHERE source = $1",
        source,
        &index,
        &mut items,
        |item, row| {
            item.targets.insert(
                row.try_get::<String, _>("target")?.parse()?,
                ItemTarget {
                    count: row
                        .try_get::<Option<i64>, _>("count")?
                        .map(u64::try_from)
                        .transpose()?,
                    comparable: row.try_get("comparable")?,
                    shape: variant(row.try_get("shape")?)?,
                    complete: row.try_get("complete")?,
                },
            );
            Ok(())
        },
    )
    .await?;
    attach(
        conn,
        "SELECT key, reference, field FROM ingestion.item_link
         WHERE source = $1
         ORDER BY key, reference, field",
        source,
        &index,
        &mut items,
        |item, row| {
            item.links.push(Link {
                reference: row.try_get::<String, _>("reference")?.parse()?,
                field: row.try_get("field")?,
            });
            Ok(())
        },
    )
    .await?;
    attach(
        conn,
        "SELECT key, kind, label, reference FROM ingestion.item_relation
         WHERE source = $1
         ORDER BY key, position",
        source,
        &index,
        &mut items,
        |item, row| {
            item.relations.push(ItemRelation {
                kind: variant(row.try_get("kind")?)?,
                label: row.try_get("label")?,
                reference: row.try_get::<String, _>("reference")?.parse()?,
            });
            Ok(())
        },
    )
    .await?;
    Ok(items)
}

fn item(row: &PgRow) -> Result<Item> {
    Ok(Item {
        reference: row.try_get::<String, _>("reference")?.parse()?,
        kind: row.try_get("kind")?,
        media_class: variant(row.try_get("media_class")?)?,
        shape: variant(row.try_get("shape")?)?,
        parent: row
            .try_get::<Option<String>, _>("parent")?
            .map(|parent| parent.parse())
            .transpose()?,
        first_date: row.try_get("first_date")?,
        last_date: row.try_get("last_date")?,
        structure_hash: row.try_get("structure_hash")?,
        facts: row.try_get::<Json<Map<String, Value>>, _>("facts")?.0,
        titles: Vec::new(),
        targets: BTreeMap::new(),
        links: Vec::new(),
        relations: Vec::new(),
    })
}

async fn attach(
    conn: &mut PgConnection,
    query: &'static str,
    source: &str,
    index: &HashMap<String, usize>,
    items: &mut [Item],
    mut add: impl FnMut(&mut Item, &PgRow) -> Result<()>,
) -> Result<()> {
    let mut rows = sqlx::query(query).bind(source).fetch(&mut *conn);
    while let Some(row) = rows.try_next().await? {
        let key: &str = row.try_get("key")?;
        let position = *index
            .get(key)
            .with_context(|| format!("{source} item {key} has detail rows but no item"))?;
        add(&mut items[position], &row)?;
    }
    Ok(())
}

fn variant<T: DeserializeOwned>(text: &str) -> Result<T> {
    Ok(T::deserialize(
        IntoDeserializer::<ValueError>::into_deserializer(text),
    )?)
}
