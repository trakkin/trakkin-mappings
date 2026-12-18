use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use futures_util::TryStreamExt;
use serde::de::{DeserializeOwned, IntoDeserializer, value::Error as ValueError};
use sqlx::{PgConnection, Row};
use trakkin_mappings_language::{Identifier, NativeRef};
use trakkin_mappings_source::{
    projection::{ItemTarget, MediaClass, Shape},
    storage::Pins,
};

use crate::{Progress, Stage};

pub(crate) struct Item {
    pub reference: NativeRef,
    pub kind: Arc<str>,
    pub media_class: MediaClass,
    pub shape: Shape,
    pub first_date: Option<NaiveDate>,
    pub targets: Vec<(Identifier, ItemTarget)>,
    pub names: Vec<Box<str>>,
    pub sequence: Vec<NativeRef>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(crate) struct Side<'a> {
    pub item: &'a str,
    pub namespace: &'a str,
    pub container: bool,
}

pub(crate) struct Catalog {
    pub rows: Vec<Item>,
    order: Vec<u32>,
    pub pins: Pins,
    pub classes: Vec<String>,
    pub deferred: Vec<NativeRef>,
    pub workset: Option<crate::workset::Workset>,
}

impl Item {
    pub fn comparable(&self, other: &Item, target: Option<&Identifier>) -> bool {
        self.media_class == other.media_class
            && self.reference.namespace() != other.reference.namespace()
            && target.is_none_or(|target| {
                [self, other].iter().all(|item| {
                    item.target(target)
                        .is_some_and(|counted| counted.comparable)
                })
            })
    }

    pub fn whole(&self) -> bool {
        match self.shape {
            Shape::Single => true,
            Shape::Run => self.targets.iter().all(|(_, target)| {
                !target.comparable
                    || target.shape != Shape::Run
                    || (target.complete && target.count == Some(1))
            }),
            Shape::Container => false,
        }
    }

    pub fn target(&self, name: &Identifier) -> Option<&ItemTarget> {
        self.targets
            .iter()
            .find_map(|(target, counted)| (target == name).then_some(counted))
    }
}

#[test]
fn supplementary_targets_do_not_change_whether_a_movie_is_whole() {
    let mut movie = crate::testing::item("example.left://movie/1", Shape::Run, Some(1));
    let mut special = movie.targets[0].1.clone();
    special.comparable = false;
    special.complete = false;
    special.count = Some(3);
    movie.targets.push(("special".parse().unwrap(), special));
    assert!(movie.whole());
    movie.targets[0].1.count = Some(2);
    assert!(!movie.whole());
}

impl Catalog {
    pub fn new(mut rows: Vec<Item>) -> Self {
        let mut order =
            (0..u32::try_from(rows.len()).expect("catalog fits u32 indexes")).collect::<Vec<_>>();
        order
            .sort_unstable_by(|&a, &b| rows[a as usize].reference.cmp(&rows[b as usize].reference));
        for row in &mut rows {
            row.targets.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        }
        Self {
            rows,
            order,
            pins: Pins::default(),
            deferred: Vec::new(),
            workset: None,
            classes: Vec::new(),
        }
    }

    pub fn shape(&self, reference: &NativeRef) -> Option<Shape> {
        self.get(reference).map(|index| self.rows[index].shape)
    }

    pub fn media_class(&self, left: &NativeRef, right: &NativeRef) -> Option<MediaClass> {
        let class = |reference| {
            self.get(reference)
                .map(|index| self.rows[index].media_class.clone())
        };
        class(left).filter(|own| class(right).as_ref() == Some(own))
    }

    pub fn side<'a>(&self, own: &'a NativeRef, other: &'a NativeRef) -> Option<Side<'a>> {
        let (mine, theirs) = (self.shape(own), self.shape(other));
        let receives = mine == Some(Shape::Container) && theirs == Some(Shape::Run);
        (!receives).then(|| Side {
            item: own.as_str(),
            namespace: other.namespace(),
            container: theirs == Some(Shape::Container),
        })
    }

    pub fn get(&self, key: &NativeRef) -> Option<usize> {
        self.order
            .binary_search_by(|&i| self.rows[i as usize].reference.cmp(key))
            .ok()
            .map(|position| self.order[position] as usize)
    }

    pub fn roots(&self) -> Option<&[String]> {
        self.workset.as_ref()?.roots.as_deref()
    }

    pub async fn load(
        conn: &mut PgConnection,
        sources: &[&str],
        classes: &[String],
        workset: Option<crate::workset::Workset>,
        progress: &(dyn Fn(Progress) + Sync),
    ) -> Result<Self> {
        let pins = match &workset {
            Some(work) => work.pins.clone(),
            None => pins(conn, sources).await?,
        };
        let region = workset.as_ref().and_then(|work| work.roots.as_deref());
        let mut rows = Vec::new();
        let mut deferred = Vec::new();
        for &source in sources {
            let through = pins.revision(source).expect("pinned source");
            load_source(
                conn,
                source,
                through,
                classes,
                region,
                &mut rows,
                &mut deferred,
            )
            .await?;
            progress(Progress {
                stage: Stage::Loading,
                rule: None,
                done: rows.len(),
                total: None,
            });
        }
        Ok(Self {
            pins,
            classes: classes.to_vec(),
            workset,
            deferred,
            ..Self::new(rows)
        })
    }
}

pub(crate) async fn pins(conn: &mut PgConnection, sources: &[&str]) -> Result<Pins> {
    let rows: Vec<(String, i64, String)> = sqlx::query_as(
        "SELECT
             source,
             CASE WHEN key IS NULL THEN revision ELSE revision - 1 END AS revision,
             fingerprint
         FROM ingestion.projection_cursor WHERE source = any($1) AND NOT rebuilding",
    )
    .bind(sources)
    .fetch_all(&mut *conn)
    .await?;
    let mut revisions = BTreeMap::new();
    for (source, revision, fingerprint) in rows {
        let definition = trakkin_mappings_source::registry::definition(&source)
            .context("Unknown source projection")?;
        ensure!(
            definition.fingerprint() == fingerprint,
            "Reproject {source} before running discovery"
        );
        revisions.insert(source, revision);
    }
    let missing = sources
        .iter()
        .filter(|source| !revisions.contains_key(**source))
        .copied()
        .collect::<Vec<_>>();
    ensure!(
        missing.is_empty(),
        "sources have never been projected: {}",
        missing.join(", ")
    );
    Ok(Pins::new(revisions))
}

async fn load_source(
    conn: &mut PgConnection,
    source: &str,
    through: i64,
    classes: &[String],
    region: Option<&[String]>,
    rows: &mut Vec<Item>,
    deferred: &mut Vec<NativeRef>,
) -> Result<()> {
    let mut index = HashMap::new();
    let mut kinds = HashSet::<Arc<str>>::new();
    let mut items = sqlx::query(
        "SELECT
             key,
             reference,
             kind,
             media_class,
             shape,
             first_date::text AS first_date,
             revision <= $2 AS pinned
         FROM ingestion.item
         WHERE
             source = $1
             AND (cardinality($3::text[]) = 0 OR media_class = any($3))
             AND ($4::text[] IS NULL OR reference = any($4))
         ORDER BY key",
    )
    .bind(source)
    .bind(through)
    .bind(classes)
    .bind(region)
    .persistent(false)
    .fetch(&mut *conn);
    while let Some(row) = items.try_next().await? {
        let reference: NativeRef = row.try_get::<&str, _>("reference")?.parse()?;
        if !row.try_get::<bool, _>("pinned")? {
            deferred.push(reference);
            continue;
        }
        index.insert(row.try_get::<String, _>("key")?, rows.len());
        rows.push(Item {
            reference,
            kind: intern(&mut kinds, row.try_get("kind")?),
            media_class: variant(row.try_get("media_class")?)?,
            shape: variant(row.try_get("shape")?)?,
            first_date: row
                .try_get::<Option<&str>, _>("first_date")?
                .map(|date| NaiveDate::parse_from_str(date, "%Y-%m-%d"))
                .transpose()?,
            targets: Vec::new(),
            names: Vec::new(),
            sequence: Vec::new(),
        });
    }
    drop(items);
    let item = |key: &str| {
        index
            .get(key)
            .copied()
            .with_context(|| format!("{source} item {key} has detail rows but no item"))
    };
    let mut targets = sqlx::query(
        "SELECT
             target.key, target.target, target.count, target.comparable, target.shape,
             target.complete
         FROM ingestion.item_target AS target
         INNER JOIN ingestion.item AS item
             ON target.source = item.source AND target.key = item.key
         WHERE
             target.source = $1
             AND item.revision <= $2
             AND (cardinality($3::text[]) = 0 OR item.media_class = any($3))
             AND ($4::text[] IS NULL OR item.reference = any($4))",
    )
    .bind(source)
    .bind(through)
    .bind(classes)
    .bind(region)
    .persistent(false)
    .fetch(&mut *conn);
    while let Some(row) = targets.try_next().await? {
        let position = item(row.try_get("key")?)?;
        rows[position].targets.push((
            row.try_get::<&str, _>("target")?.parse()?,
            ItemTarget {
                count: row
                    .try_get::<Option<i64>, _>("count")?
                    .map(u64::try_from)
                    .transpose()?,
                comparable: row.try_get("comparable")?,
                shape: variant(row.try_get("shape")?)?,
                complete: row.try_get("complete")?,
            },
        ));
    }
    drop(targets);
    let mut relations = sqlx::query(
        "SELECT relation.key, relation.reference
         FROM ingestion.item_relation AS relation
         INNER JOIN ingestion.item AS item
             ON relation.source = item.source AND relation.key = item.key
         WHERE
             relation.source = $1
             AND item.revision <= $2
             AND relation.kind IN ('sequel', 'prequel')
             AND (cardinality($3::text[]) = 0 OR item.media_class = any($3))
             AND ($4::text[] IS NULL OR item.reference = any($4))
         ORDER BY relation.key, relation.position",
    )
    .bind(source)
    .bind(through)
    .bind(classes)
    .bind(region)
    .persistent(false)
    .fetch(&mut *conn);
    while let Some(row) = relations.try_next().await? {
        let position = item(row.try_get("key")?)?;
        rows[position]
            .sequence
            .push(row.try_get::<&str, _>("reference")?.parse()?);
    }
    drop(relations);
    let mut titles = sqlx::query(
        "SELECT title.key, title.normalized
         FROM ingestion.item_title AS title
         INNER JOIN ingestion.item AS item
             ON title.source = item.source AND title.key = item.key
         WHERE
             title.source = $1
             AND item.revision <= $2
             AND item.shape = 'run'
             AND (cardinality($3::text[]) = 0 OR item.media_class = any($3))
             AND ($4::text[] IS NULL OR item.reference = any($4))
         ORDER BY title.key, title.position",
    )
    .bind(source)
    .bind(through)
    .bind(classes)
    .bind(region)
    .persistent(false)
    .fetch(&mut *conn);
    while let Some(row) = titles.try_next().await? {
        let position = item(row.try_get("key")?)?;
        if rows[position].whole() {
            rows[position]
                .names
                .push(row.try_get::<&str, _>("normalized")?.into());
        }
    }
    Ok(())
}

fn intern(set: &mut HashSet<Arc<str>>, text: &str) -> Arc<str> {
    if let Some(interned) = set.get(text) {
        return interned.clone();
    }
    let interned = Arc::<str>::from(text);
    set.insert(interned.clone());
    interned
}

fn variant<T: DeserializeOwned>(text: &str) -> Result<T> {
    Ok(T::deserialize(
        IntoDeserializer::<ValueError>::into_deserializer(text),
    )?)
}
