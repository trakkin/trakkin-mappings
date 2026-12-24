use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, Row, Transaction};
use trakkin_mappings_language::NativeRef;

use super::{
    filters::Field,
    search::{Search, SearchCursor, SearchPage},
};
use crate::{
    projection::{
        Link, Released, State, TargetDescriptor, domains, observation_key, public_https_url,
    },
    registry::{definition, registered},
};

#[derive(Default)]
pub struct ObservedFields {
    pub types: Vec<String>,
    pub metadata: Vec<Field>,
}

#[derive(Clone)]
pub struct Catalog {
    pool: PgPool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct NativeDocument {
    pub reference: NativeRef,
    pub revision: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    pub state: State,
    #[serde(default)]
    pub titles: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    pub image_url: Option<String>,
    pub kind: Option<String>,
    pub media_class: Option<String>,
    pub status: Option<String>,
    pub year: Option<u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub counts: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released: Option<Released>,
    #[serde(default)]
    pub relations: Vec<NativeRelation>,
    #[serde(default)]
    pub targets: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct NativeRelation {
    pub kind: String,
    pub reference: NativeRef,
}

#[derive(Clone, Debug, Serialize)]
pub struct NativeEntry {
    pub reference: NativeRef,
    pub state: &'static str,
    pub document: Option<NativeDocument>,
    #[serde(skip)]
    pub metadata: Vec<(String, String)>,
}

impl NativeDocument {
    pub fn title(&self) -> &str {
        self.display_title
            .as_deref()
            .or_else(|| self.titles.first().map(String::as_str))
            .unwrap_or_else(|| self.reference.opaque())
    }

    pub fn type_label(&self) -> Option<&'static str> {
        let source = definition(self.reference.namespace())?;
        Some(source.projection.type_label(self.kind.as_deref()?))
    }

    pub fn target(&self, target: &str) -> Option<TargetDescriptor> {
        let source = definition(self.reference.namespace())?;
        source.projection.target(self.kind.as_deref()?, target)
    }

    pub fn source_link(&self) -> Option<String> {
        if self.state != State::Present {
            return None;
        }
        self.source_url.as_deref().and_then(public_https_url)
    }

    pub fn image(&self) -> Option<String> {
        self.image_url.as_deref().and_then(public_https_url)
    }
}

impl Catalog {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn sources(&self) -> Result<Vec<String>> {
        let mut sources: Vec<String> = sqlx::query_scalar("SELECT source FROM ingestion.sources")
            .fetch_all(&self.pool)
            .await?;
        sources.extend(
            registered()
                .iter()
                .map(|source| source.namespace.to_owned()),
        );
        sources.sort_unstable();
        sources.dedup();
        Ok(sources)
    }

    pub async fn lookup(
        &self,
        references: &[&NativeRef],
    ) -> Result<BTreeMap<NativeRef, NativeEntry>> {
        let mut references = references.to_vec();
        references.sort_unstable();
        references.dedup();
        self.lookup_entries(&references, false).await
    }

    pub async fn inspect(&self, reference: &NativeRef) -> Result<NativeEntry> {
        Ok(self
            .lookup_entries(&[reference], true)
            .await?
            .remove(reference)
            .expect("requested entry"))
    }

    async fn lookup_entries(
        &self,
        references: &[&NativeRef],
        include_metadata: bool,
    ) -> Result<BTreeMap<NativeRef, NativeEntry>> {
        let mut entries = BTreeMap::new();
        let mut keys = Vec::new();
        let mut sources = Vec::new();
        let mut names = Vec::new();
        for &reference in references {
            let key = observation_key(reference).ok();
            let state = if key.is_some() {
                "Source unavailable"
            } else if domains(reference.namespace()).is_some() {
                "Unsupported native ID"
            } else {
                "Unmirrored"
            };
            keys.push(key);
            sources.push(reference.namespace());
            names.push(reference.as_str());
            entries.insert(
                reference.clone(),
                NativeEntry {
                    reference: reference.clone(),
                    state,
                    document: None,
                    metadata: Vec::new(),
                },
            );
        }
        if keys.is_empty() {
            return Ok(entries);
        }
        let mut tx = self.read().await?;
        if installed(&mut tx).await? {
            let rows = sqlx::query(
                "SELECT
                     v.ordinality,
                     r.deleted,
                     CASE WHEN p.revision = r.revision THEN p.document END AS document,
                     CASE WHEN $4 AND p.revision = r.revision THEN (
                         SELECT
                             jsonb_object_agg(
                                 n.name, coalesce(f.content, f.amount::text)
                             )
                         FROM ingestion.field_values f
                         JOIN ingestion.field_names n USING (field_id)
                         WHERE f.projection_id = p.projection_id
                     ) END AS fields
                 FROM
                     unnest($1::text[], $2::text[], $3::text[]) WITH ORDINALITY v (
                         source, key, reference, ordinality
                     )
                 LEFT JOIN ingestion.native_projection p USING (source, reference)
                 LEFT JOIN
                     ingestion.records r
                     ON (r.source, r.key) = (v.source, coalesce(p.key, v.key))",
            )
            .bind(sources)
            .bind(&keys)
            .bind(names)
            .bind(include_metadata)
            .fetch_all(&mut *tx)
            .await
            .context("Looking up catalog entries")?;
            let mut decoder = super::documents::Decoder::default();
            for row in rows {
                let position = (row.try_get::<i64, _>("ordinality")? - 1) as usize;
                let reference = references[position];
                let entry = entries.get_mut(reference).expect("initialized reference");
                entry.state = match row.try_get::<Option<bool>, _>("deleted")? {
                    None if keys[position].is_none() => entry.state,
                    None => "Unacquired",
                    Some(true) => "Deleted upstream",
                    Some(false) => match row.try_get::<Option<&[u8]>, _>("document")? {
                        Some(bytes) => {
                            let document = decoder.decode(bytes)?;
                            let state = if document.state == State::Present {
                                let fields: Option<sqlx::types::Json<BTreeMap<String, String>>> =
                                    row.try_get("fields")?;
                                if let Some(fields) = fields {
                                    entry.metadata = fields.0.into_iter().collect();
                                }
                                "Present"
                            } else {
                                "Invalid source observation"
                            };
                            entry.document = Some(document);
                            state
                        }
                        None => "Awaiting metadata projection",
                    },
                };
            }
        }
        tx.commit().await?;
        Ok(entries)
    }

    pub async fn observed_fields(&self) -> Result<ObservedFields> {
        let mut tx = self.read().await?;
        if !installed(&mut tx).await? {
            return Ok(ObservedFields::default());
        }
        let names: BTreeMap<(String, String), i32> =
            sqlx::query_as("SELECT source, name, field_id FROM ingestion.field_names")
                .fetch_all(&mut *tx)
                .await?
                .into_iter()
                .map(|(source, name, id)| ((source, name), id))
                .collect();
        let shapes: Vec<(String, Option<String>, Vec<String>)> = sqlx::query_as(
            "WITH RECURSIVE shapes (source, type, field_set_id) AS (
                     (
                         SELECT source, type, field_set_id FROM ingestion.projections
                         ORDER BY 1, 2, 3 LIMIT 1
                     )
                     UNION ALL
                     SELECT next.* FROM shapes CROSS JOIN LATERAL (
                         SELECT entry.source, entry.type, entry.field_set_id
                         FROM ingestion.projections entry
                         WHERE
                             (entry.source, entry.type, entry.field_set_id)
                             > (shapes.source, shapes.type, shapes.field_set_id)
                         ORDER BY 1, 2, 3 LIMIT 1
                     ) next
                 )

                 SELECT shapes.source, shapes.type, fields.field_types
                 FROM shapes JOIN ingestion.field_sets fields ON fields.id = shapes.field_set_id",
        )
        .fetch_all(&mut *tx)
        .await
        .context("Loading catalog filter fields")?;
        tx.commit().await?;
        let mut types = BTreeSet::new();
        let mut metadata = BTreeMap::new();
        for (source, label, fields) in shapes {
            types.extend(label);
            for field in fields {
                if let Some((kind, name)) = field.split_once(':') {
                    metadata.insert((source.clone(), name.to_owned()), kind == "number");
                }
            }
        }
        Ok(ObservedFields {
            types: types.into_iter().collect(),
            metadata: metadata
                .into_iter()
                .filter_map(|((source, name), number)| {
                    let id = *names.get(&(source.clone(), name.clone()))?;
                    Some(Field::metadata(source, id, &name, number))
                })
                .collect(),
        })
    }

    pub async fn search(
        &self,
        search: &Search<'_>,
        after: Option<SearchCursor>,
        size: u32,
    ) -> Result<SearchPage> {
        let mut tx = self.read_with_timeout("15s").await?;
        let page = if installed(&mut tx).await? {
            search.page(&mut tx, after, size).await?
        } else {
            SearchPage::default()
        };
        tx.commit().await?;
        Ok(page)
    }

    pub async fn entry_counts(&self) -> Result<BTreeMap<String, BTreeMap<String, i64>>> {
        let mut tx = self.read().await?;
        let mut sources: BTreeMap<String, BTreeMap<String, i64>> = registered()
            .iter()
            .map(|source| (source.namespace.to_owned(), BTreeMap::new()))
            .collect();
        if installed(&mut tx).await? {
            let rows: Vec<(String, String, i64)> = sqlx::query_as(
                "SELECT source, type, count(*) AS entries FROM ingestion.projections
                 WHERE type IS NOT NULL GROUP BY source, type",
            )
            .fetch_all(&mut *tx)
            .await?;
            for (source, label, count) in rows {
                sources.entry(source).or_default().insert(label, count);
            }
        }
        tx.commit().await?;
        Ok(sources)
    }

    async fn read(&self) -> Result<Transaction<'_, Postgres>> {
        self.read_with_timeout("5s").await
    }

    async fn read_with_timeout(&self, timeout: &str) -> Result<Transaction<'_, Postgres>> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        sqlx::query("SELECT set_config('statement_timeout', $1, true)")
            .bind(timeout)
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }
}

pub async fn installed(tx: &mut Transaction<'_, Postgres>) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT to_regclass('ingestion.native_projection') IS NOT NULL")
        .fetch_one(&mut **tx)
        .await
}
