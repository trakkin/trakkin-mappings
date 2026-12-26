use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sqlx::{Row as _, types::Json};

use super::{
    Record,
    documents::Encoder,
    postgres::ingestion_client,
    projected_record::{ProjectedRecord, materialize},
    records::Page,
    session::{Session, Transaction},
};
use crate::registry::SourceDefinition;

const ITEM_STATEMENTS: [&str; 5] = [
    "INSERT INTO ingestion.item(source,key,revision,digest,reference,kind,media_class,shape,
        first_date,last_date,structure_hash,facts)
     SELECT $1,input.key,input.revision,input.digest,f->>'reference',f->>'kind',f->>'media_class',f->>'shape',
        (f->>'first_date')::date,(f->>'last_date')::date,f->>'structure_hash',f->'facts'
     FROM jsonb_to_recordset($2) AS input(key text,revision bigint,digest text,item jsonb),
        LATERAL (SELECT input.item AS f) item",
    "INSERT INTO ingestion.item_title(source,key,position,kind,title,normalized,media_class,first_date)
     SELECT $1,input.key,t.position,t.value->>'kind',t.value->>'text',t.value->>'normalized',
        input.item->>'media_class',(input.item->>'first_date')::date
     FROM jsonb_to_recordset($2) AS input(key text,item jsonb),
        jsonb_array_elements(input.item->'titles') WITH ORDINALITY AS t(value,position)",
    "INSERT INTO ingestion.item_target(source,key,target,count,comparable,shape,complete)
     SELECT $1,input.key,t.key,(t.value->>'count')::bigint,(t.value->>'comparable')::boolean,
        t.value->>'shape',(t.value->>'complete')::boolean
     FROM jsonb_to_recordset($2) AS input(key text,item jsonb), jsonb_each(input.item->'targets') AS t",
    "INSERT INTO ingestion.item_link(source,key,reference,field)
     SELECT $1,input.key,l.value->>'reference',l.value->>'field'
     FROM jsonb_to_recordset($2) AS input(key text,item jsonb), jsonb_array_elements(input.item->'links') AS l",
    "INSERT INTO ingestion.item_relation(source,key,position,kind,label,reference)
     SELECT $1,input.key,r.position,r.value->>'kind',r.value->>'label',r.value->>'reference'
     FROM jsonb_to_recordset($2) AS input(key text,item jsonb),
        jsonb_array_elements(input.item->'relations') WITH ORDINALITY AS r(value,position)",
];

pub struct NativeIndexer {
    client: Session,
    source: String,
}

pub fn refresh_native(url: &str, source: &str) -> Result<bool> {
    ensure!(
        crate::projection::domains(source).is_some(),
        "unmirrored source {source}"
    );
    let mut client = ingestion_client(url)?;
    let mut transaction = client.transaction()?;
    let progress = project_through(&mut transaction, source, None, 256)?;
    transaction.commit()?;
    Ok(progress)
}

pub fn index_native(url: &str, source: &str) -> Result<()> {
    index_native_records(url, source, false)
}

pub fn rebuild_native(url: &str, source: &str) -> Result<()> {
    index_native_records(url, source, true)
}

fn index_native_records(url: &str, source: &str, mut rebuild: bool) -> Result<()> {
    ensure!(
        crate::projection::domains(source).is_some(),
        "unmirrored source {source}"
    );
    let mut client = ingestion_client(url)?;
    loop {
        let mut transaction = client.transaction()?;
        if std::mem::take(&mut rebuild) {
            transaction.execute(
                "UPDATE ingestion.projection_cursor SET fingerprint='' WHERE source=$1",
                &[&source],
            )?;
        }
        let progress = project_through(&mut transaction, source, None, 2048)?;
        transaction.commit()?;
        if progress {
            return Ok(());
        }
    }
}

impl NativeIndexer {
    pub fn connect(url: &str, source: &str) -> Result<Self> {
        ensure!(
            crate::projection::domains(source).is_some(),
            "unmirrored source {source}"
        );
        let client = Session::projector(url)?;
        Ok(Self {
            client,
            source: source.into(),
        })
    }

    pub fn step(&mut self, through: Option<i64>) -> Result<bool> {
        let mut transaction = self.client.transaction()?;
        let progress = project_through(&mut transaction, &self.source, through, 256)?;
        transaction.commit()?;
        Ok(progress)
    }
}

fn project_through(
    transaction: &mut Transaction<'_>,
    source: &str,
    through: Option<i64>,
    batch_size: usize,
) -> Result<bool> {
    let definition = crate::registry::definition(source)
        .with_context(|| format!("unmirrored source {source}"))?;
    let fingerprint = definition.fingerprint();
    transaction.execute(
        "INSERT INTO ingestion.projection_cursor(source,fingerprint) SELECT source,$2 FROM ingestion.sources WHERE source=$1
         ON CONFLICT DO NOTHING", &[&source,&fingerprint],
    )?;
    let Some(cursor) = transaction.query_opt(
        "SELECT revision,key,fingerprint,rebuilding FROM ingestion.projection_cursor WHERE source=$1 FOR UPDATE",
        &[&source],
    )?
    else {
        return Ok(true);
    };
    let changed = cursor.get::<&str, _>(2) != fingerprint;
    let rebuilding = changed || cursor.get::<bool, _>(3);
    let (after_revision, after_key): (i64, Option<String>) = if changed {
        transaction.execute(
            "DELETE FROM ingestion.removed_identifier WHERE source=$1",
            &[&source],
        )?;
        transaction.execute(
            "DELETE FROM ingestion.retired_item WHERE source=$1",
            &[&source],
        )?;
        transaction.execute("UPDATE ingestion.projection_cursor SET fingerprint=$2,revision=0,key=NULL,rebuilding=true,generation=gen_random_uuid() WHERE source=$1",&[&source,&fingerprint])?;
        (0, None)
    } else {
        (cursor.get(0), cursor.get(1))
    };
    let head: i64 = transaction
        .query_one(
            "SELECT revision FROM ingestion.sources WHERE source=$1",
            &[&source],
        )?
        .get(0);
    let head = if rebuilding {
        head
    } else {
        through.map_or(head, |through| head.min(through))
    };
    if !rebuilding && (after_revision > head || (after_revision == head && after_key.is_none())) {
        return Ok(true);
    }
    let domains = definition.root_domains().collect::<Vec<_>>();
    let Page { records, complete } = transaction.projection_page(
        source,
        &domains,
        after_revision,
        after_key.as_deref(),
        head,
        batch_size,
    )?;
    if !records.is_empty() {
        store_batch(transaction, definition, &records)?;
    }
    let (revision, key) = if complete {
        (head, None)
    } else {
        let last = records.last().expect("nonempty incomplete batch");
        (last.revision, Some(last.key.as_str()))
    };
    transaction.execute(
        "UPDATE ingestion.projection_cursor SET revision=$2,key=$3,rebuilding=$4 WHERE source=$1",
        &[&source, &revision, &key, &(rebuilding && !complete)],
    )?;
    Ok(complete)
}

fn register_fields(
    transaction: &mut Transaction<'_>,
    source: &str,
    rows: &[ProjectedRecord<'_>],
) -> Result<()> {
    let mut shapes = HashMap::new();
    for row in rows {
        let fields = &row.fields;
        let shape = fields
            .iter()
            .map(|(key, value)| (key, std::mem::discriminant(value)))
            .collect::<Vec<_>>();
        shapes.entry(shape).or_insert(fields);
    }
    transaction.execute(
        "WITH inputs AS (
            SELECT jsonb_array_elements($2) AS fields
         ), names AS (
            INSERT INTO ingestion.field_names (source, name)
            SELECT $1, f.name FROM (
                SELECT DISTINCT jsonb_object_keys(fields) AS name FROM inputs
            ) f
            WHERE NOT EXISTS (
                SELECT 1 FROM ingestion.field_names n WHERE n.source=$1 AND n.name=f.name
            )
            ON CONFLICT DO NOTHING
         ), shapes AS (
            SELECT DISTINCT ingestion.field_types(fields) AS types FROM inputs
         )
         INSERT INTO ingestion.field_sets (field_types)
         SELECT types FROM shapes
         WHERE NOT EXISTS (SELECT 1 FROM ingestion.field_sets s WHERE s.field_types=shapes.types)
         ORDER BY types
         ON CONFLICT DO NOTHING",
        &[&source, &Json(shapes.into_values().collect::<Vec<_>>())],
    )?;
    Ok(())
}

fn store_batch(
    transaction: &mut Transaction<'_>,
    definition: &SourceDefinition,
    records: &[Record],
) -> Result<()> {
    let source = definition.namespace;
    let mut encoder = Encoder::new()?;
    let rows = records
        .iter()
        .map(|record| materialize(definition, record, &mut encoder))
        .collect::<Result<Vec<_>>>()?;
    let documents = rows
        .iter()
        .map(|row| row.document.as_slice())
        .collect::<Vec<_>>();
    register_fields(transaction, source, &rows)?;
    transaction.execute(
        r#"
WITH input AS MATERIALIZED (
    SELECT * FROM ROWS FROM (
        jsonb_to_recordset($2) AS (
            key text, revision bigint, state text, type text, first_date date, display_title text,
            search_text text, fields jsonb
        )
    ) WITH ORDINALITY
), documents AS (
    INSERT INTO ingestion.projections AS p (
        source, key, revision, document, state, type, first_date, display_title, search_terms, field_set_id
    )
    SELECT $1, i.key, i.revision, body.bytes, i.state,
           i.type, i.first_date, i.display_title, strip(to_tsvector('simple', i.search_text)), s.id
    FROM input i
    LEFT JOIN unnest($3::bytea[]) WITH ORDINALITY AS body(bytes, ordinality) USING (ordinality)
    LEFT JOIN ingestion.field_sets s ON s.field_types=ingestion.field_types(i.fields)
    ON CONFLICT (source, key) DO UPDATE SET
        revision = excluded.revision,
        document = excluded.document, state = excluded.state, type = excluded.type,
        first_date = excluded.first_date, display_title = excluded.display_title,
        search_terms = excluded.search_terms,
        field_set_id = excluded.field_set_id
    RETURNING key, projection_id
), removed AS (
    DELETE FROM ingestion.field_values v USING input i, documents d, ingestion.field_names n
    WHERE d.key=i.key AND v.projection_id=d.projection_id AND n.field_id=v.field_id AND NOT (i.fields ? n.name)
)
INSERT INTO ingestion.field_values AS stored (projection_id, field_id, content, amount)
SELECT d.projection_id, n.field_id,
       CASE WHEN jsonb_typeof(f.value) = 'string' THEN f.value #>> '{}' END,
       CASE WHEN jsonb_typeof(f.value) = 'number' THEN f.value::numeric END
FROM input i JOIN documents d USING (key)
CROSS JOIN LATERAL jsonb_each(i.fields) f
LEFT JOIN ingestion.field_names n ON n.source=$1 AND n.name=f.key
ON CONFLICT (projection_id, field_id) DO UPDATE SET
    content = excluded.content, amount = excluded.amount
WHERE (stored.content, stored.amount) IS DISTINCT FROM (excluded.content, excluded.amount)
"#,
        &[&source, &Json(&rows), &documents],
    )?;
    store_items(transaction, source, rows)
}

fn store_items(
    transaction: &mut Transaction<'_>,
    source: &str,
    rows: Vec<ProjectedRecord<'_>>,
) -> Result<()> {
    let keys = rows.iter().map(|row| row.key).collect::<Vec<_>>();
    let current = transaction
        .query(
            "SELECT key,digest FROM ingestion.item WHERE source=$1 AND key=ANY($2)",
            &[&source, &keys],
        )?
        .into_iter()
        .map(|row| Ok((row.try_get::<String, _>(0)?, row.try_get::<String, _>(1)?)))
        .collect::<Result<HashMap<_, _>>>()?;
    let mut stale = Vec::new();
    let mut items = Vec::new();
    for row in rows {
        let item = row.item.map(serde_json::to_value).transpose()?;
        let digest = item.as_ref().map(crate::content_hash).transpose()?;
        if current.get(row.key) == digest.as_ref() {
            continue;
        }
        if current.contains_key(row.key) {
            stale.push(row.key);
        }
        if let Some(digest) = digest {
            items.push(json!({
                "key": row.key, "revision": row.revision, "digest": digest, "item": item,
            }));
        }
    }
    if !stale.is_empty() {
        transaction.execute(
            "INSERT INTO ingestion.retired_item (
                source, revision, key, reference, media_class, first_date, shape, titles, relatives
             )
             SELECT i.source, p.revision, i.key, i.reference, i.media_class, i.first_date, i.shape,
                    ARRAY(SELECT t.normalized FROM ingestion.item_title t WHERE t.source=i.source AND t.key=i.key),
                    ARRAY(SELECT r.reference FROM ingestion.item_relation r WHERE r.source=i.source AND r.key=i.key AND r.kind IN ('sequel','prequel'))
             FROM ingestion.item i JOIN ingestion.native_projection p USING(source,key)
             WHERE i.source=$1 AND i.key=ANY($2)",
            &[&source, &stale],
        )?;
        transaction.execute(
            "WITH old AS (
                 SELECT key, reference FROM ingestion.item WHERE source=$1 AND key=ANY($2)
                 UNION ALL
                 SELECT key, reference FROM ingestion.item_link WHERE source=$1 AND key=ANY($2)
             )
             INSERT INTO ingestion.removed_identifier (source, reference, revision)
             SELECT $1, old.reference, max(p.revision)
             FROM old JOIN ingestion.native_projection p ON p.source=$1 AND p.key=old.key
             GROUP BY old.reference
             ON CONFLICT (source, reference) DO UPDATE SET revision=excluded.revision",
            &[&source, &stale],
        )?;
        transaction.execute(
            "DELETE FROM ingestion.item WHERE source=$1 AND key=ANY($2)",
            &[&source, &stale],
        )?;
    }
    if !items.is_empty() {
        let items = Value::Array(items);
        for statement in ITEM_STATEMENTS {
            transaction.execute(statement, &[&source, &items])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
