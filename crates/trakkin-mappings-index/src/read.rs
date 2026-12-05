use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use sqlx::{Postgres, QueryBuilder, Transaction};
use trakkin_mappings_language::{
    Alignment, Composition, Digest, Domain, EVALUATION_REVISION, Expression, Interval, Meaning,
    NativeRef, Polarity, resolve,
};
use trakkin_mappings_source::storage::{
    catalog::{self, NativeHit, NativePage},
    filters::Filters,
    native_search::{NativeSearch, SearchCursor},
};

use super::{Index, indexed_digest, reference_hash};
use crate::{Commit, Error, Evaluated, Result};

#[derive(Default, sqlx::FromRow)]
pub struct MappingCounts {
    pub total: i64,
    #[sqlx(json)]
    pub by_source: BTreeMap<String, i64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MappingCoverage {
    Direct,
    Structural,
    Review,
}

#[derive(Debug, Default)]
pub struct Browse<'a> {
    pub expected: Option<&'a Commit>,
    pub after: Option<&'a Digest>,
    pub descending: bool,
    pub query: &'a str,
    pub filters: Filters,
    pub root_only: bool,
    pub axis: Option<(&'a NativeRef, &'a str, i64)>,
    pub public_sources: &'a [String],
}

pub struct BrowsePage {
    pub rows: Vec<BrowseRow>,
    pub next: Option<Digest>,
}

#[derive(Serialize)]
pub struct BrowseRow {
    pub id: Digest,
    pub source: String,
    pub operator: String,
    pub mode: String,
    pub shapes: Vec<String>,
}

pub(super) struct Facets<'a> {
    pub mode: &'static str,
    pub left: Vec<&'a str>,
    pub right: Vec<&'a str>,
    pub shapes: Vec<&'static str>,
    pub targets: Vec<&'a str>,
    pub roots: BTreeSet<&'a NativeRef>,
    pub whole: BTreeSet<&'a NativeRef>,
}

#[derive(sqlx::FromRow)]
struct Candidate {
    #[sqlx(flatten)]
    hit: NativeHit,
    reference: String,
    source: String,
    key: String,
}

impl Index {
    pub async fn record_sources(&self, ids: &[Digest]) -> Result<BTreeMap<Digest, String>> {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let rows: Vec<(String, Vec<u8>)> = sqlx::query_as(
            r#"
SELECT id, source
FROM corpus.assertion
WHERE
    generation = (SELECT generation FROM corpus.state WHERE evaluator = $2)
    AND id = ANY($1)
"#,
        )
        .bind(ids.iter().map(ToString::to_string).collect::<Vec<_>>())
        .bind(EVALUATION_REVISION)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|(id, source)| Ok((indexed_digest(id)?, super::record_source(source)?)))
            .collect()
    }

    pub async fn mapping_counts(&self) -> Result<Option<MappingCounts>> {
        Ok(sqlx::query_as(
            "SELECT assertion_count AS total, source_counts AS by_source
             FROM corpus.state WHERE visible IS NOT NULL AND evaluator = $1",
        )
        .bind(EVALUATION_REVISION)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn mapping_coverage(
        &self,
        expected: &Commit,
        references: &[NativeRef],
    ) -> Result<BTreeMap<String, MappingCoverage>> {
        if references.is_empty() {
            return Ok(BTreeMap::new());
        }
        if references.len() > 100 {
            return Err(Error::Limit("mapping coverage lookup exceeds 100 entries"));
        }
        let mut tx = self.read_transaction().await?;
        let (_, generation) = self.capture(&mut tx, Some(expected)).await?;
        let mapped = coverage(&mut tx, generation, references).await?;
        tx.commit().await?;
        Ok(mapped)
    }

    pub async fn unmapped_search(
        &self,
        expected: Option<&Commit>,
        search: &NativeSearch<'_>,
        after: Option<&SearchCursor>,
        limit: u32,
    ) -> Result<NativePage> {
        let mut tx = self.read_transaction().await?;
        let snapshot = match expected {
            Some(revision) => Some(self.capture(&mut tx, Some(revision)).await?),
            None => self.visible_snapshot(&mut tx).await?,
        };
        if !catalog::installed(&mut tx).await? {
            return Ok(NativePage::default());
        }
        let limit = limit.clamp(1, NativePage::MAX_SIZE);
        let page = if let Some((_, generation)) = snapshot {
            unmapped_page(&mut tx, search, after, generation, limit).await?
        } else {
            let query = search.page_query(after, limit).map_err(Error::Invalid)?;
            NativePage::fetch(query, &mut tx, limit).await?
        };
        tx.commit().await?;
        Ok(page)
    }

    pub async fn browse(&self, filter: &Browse<'_>, limit: u32) -> Result<BrowsePage> {
        let limit = limit.clamp(1, 100);
        let mut tx = self.read_transaction().await?;
        let (_, generation) = self.capture(&mut tx, filter.expected).await?;
        let sources = if !filter.query.is_empty()
            && !filter.public_sources.is_empty()
            && catalog::installed(&mut tx).await?
        {
            filter.public_sources
        } else {
            &[]
        };
        let mut rows = filter
            .fetch(&mut tx, generation, limit + 1, sources)
            .await?;
        let limit = limit as usize;
        let next = (rows.len() > limit).then(|| rows[limit - 1].id.clone());
        rows.truncate(limit);
        tx.commit().await?;
        Ok(BrowsePage { rows, next })
    }

    pub async fn preview_context(
        &self,
        revision: &Commit,
        ids: &[Digest],
        opposite: &[Digest],
    ) -> Result<(BTreeMap<Digest, Digest>, BTreeSet<Digest>)> {
        let mut tx = self.read_transaction().await?;
        let (_, generation) = self.capture(&mut tx, Some(revision)).await?;
        let ids: Vec<_> = ids.iter().map(ToString::to_string).collect();
        let opposite: Vec<_> = opposite.iter().map(ToString::to_string).collect();
        let rows: Vec<(String, String)> = sqlx::query_as(
            r#"
SELECT id, meaning
FROM corpus.assertion
WHERE generation = $1 AND id = ANY($2)
"#,
        )
        .bind(generation)
        .bind(ids)
        .fetch_all(&mut *tx)
        .await?;
        let matches: Vec<String> = sqlx::query_scalar(
            r#"
SELECT DISTINCT meaning
FROM corpus.assertion
WHERE generation = $1 AND meaning = ANY($2)
"#,
        )
        .bind(generation)
        .bind(opposite)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        let reviewed = rows
            .into_iter()
            .map(|(id, meaning)| Ok((indexed_digest(id)?, indexed_digest(meaning)?)))
            .collect::<Result<_>>()?;
        let conflicts = matches
            .into_iter()
            .map(indexed_digest)
            .collect::<Result<_>>()?;
        Ok((reviewed, conflicts))
    }
}

async fn unmapped_page(
    tx: &mut Transaction<'_, Postgres>,
    search: &NativeSearch<'_>,
    after: Option<&SearchCursor>,
    generation: i64,
    limit: u32,
) -> Result<NativePage> {
    let mut available = vec![];
    let mut cursor = after.map(|c| SearchCursor(c.0.clone(), c.1.clone()));
    loop {
        let mut window = search
            .page_query(cursor.as_ref(), NativePage::MAX_SIZE)
            .map_err(Error::Invalid)?
            .selected();
        let mut rows = window
            .push(
                "SELECT document, hash, source, key, reference FROM selected ORDER BY source, key",
            )
            .build_query_as::<Candidate>()
            .fetch_all(&mut **tx)
            .await?;
        let exhausted = rows.len() <= NativePage::MAX_SIZE as usize;
        rows.truncate(NativePage::MAX_SIZE as usize);
        cursor = rows
            .last()
            .map(|r| SearchCursor(r.source.clone(), r.key.clone()));
        let refs = rows
            .iter()
            .map(|r| {
                r.reference
                    .parse()
                    .map_err(|_| Error::Rebuild("invalid reference"))
            })
            .collect::<Result<Vec<_>>>()?;
        let mapped = coverage(tx, generation, &refs).await?;
        available.extend(
            rows.into_iter()
                .filter(|r| mapped.get(&r.reference) != Some(&MappingCoverage::Direct))
                .map(|r| r.hit),
        );
        if exhausted || available.len() > limit as usize {
            return Ok(NativePage::from_rows(available, limit)?);
        }
    }
}

async fn coverage(
    tx: &mut Transaction<'_, Postgres>,
    generation: i64,
    references: &[NativeRef],
) -> Result<BTreeMap<String, MappingCoverage>> {
    let mut result = BTreeMap::new();
    let mut pending = vec![references];
    while let Some(roots) = pending.pop() {
        match resolve_coverage(tx, generation, roots).await {
            Ok(rows) => result.extend(rows),
            Err(Error::Limit(_)) if roots.len() > 1 => {
                let (left, right) = roots.split_at(roots.len() / 2);
                pending.extend([left, right]);
            }
            Err(Error::Limit(_)) if roots.len() == 1 => {
                result.insert(roots[0].to_string(), MappingCoverage::Review);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(result)
}

async fn resolve_coverage(
    tx: &mut Transaction<'_, Postgres>,
    generation: i64,
    references: &[NativeRef],
) -> Result<BTreeMap<String, MappingCoverage>> {
    let requested = references.iter().cloned().collect::<BTreeSet<_>>();
    let mut seen = requested.clone();
    let mut pending = requested.clone();
    let mut claims = BTreeMap::new();
    while !pending.is_empty() {
        let refs = std::mem::take(&mut pending);
        let keys = refs.iter().map(NativeRef::as_str).collect::<Vec<_>>();
        let hashes = refs.iter().map(reference_hash).collect::<Vec<_>>();
        let rows = sqlx::query_as::<_, (String, String)>(
            "SELECT DISTINCT a.id, a.payload
            FROM unnest($2::text[], $3::text[]) v (reference, hash)
            JOIN
                corpus.native_reference r
                ON
                    r.generation = $1
                    AND r.reference_hash = v.hash
                    AND r.reference = v.reference
            JOIN corpus.assertion a USING (generation, id) LIMIT 100001",
        )
        .bind(generation)
        .bind(keys)
        .bind(hashes)
        .fetch_all(&mut **tx)
        .await?;
        for (id, payload) in rows {
            if claims.contains_key(&id) {
                continue;
            }
            if claims.len() >= 100_000 {
                return Err(Error::Limit("mapping coverage component"));
            }
            let meaning = Meaning::from_canonical_json(&payload)
                .ok_or(Error::Rebuild("invalid indexed meaning"))?;
            for root in meaning
                .left
                .iter()
                .chain(&meaning.right)
                .map(|i| i.domain.root())
            {
                if seen.insert(root.clone()) {
                    pending.insert(root.clone());
                }
            }
            claims.insert(id, (0, meaning));
        }
    }
    let resolved = resolve(claims.into_values(), 200_000)
        .map_err(|_| Error::Limit("mapping coverage comparisons"))?;
    let mut review = BTreeSet::new();
    for &index in &resolved.disputed {
        if let Some(denial) = &resolved.effective[index]
            && denial.operator.polarity == Polarity::Reject
        {
            review.extend(
                denial
                    .left
                    .iter()
                    .chain(&denial.right)
                    .map(|i| i.domain.root().clone()),
            );
        }
    }
    let mut mapped = BTreeMap::new();
    for meaning in resolved
        .effective
        .into_iter()
        .flatten()
        .filter(|m| m.operator.polarity == Polarity::Assert)
    {
        let address = meaning.is_address_proof();
        for interval in meaning.left.iter().chain(&meaning.right) {
            let root = interval.domain.root();
            if !requested.contains(root) {
                continue;
            }
            if !address && matches!(interval.domain, Domain::Id(_)) {
                mapped.insert(root.to_string(), MappingCoverage::Direct);
            } else {
                mapped
                    .entry(root.to_string())
                    .or_insert(MappingCoverage::Structural);
            }
        }
    }
    for root in requested.intersection(&review) {
        mapped.insert(root.to_string(), MappingCoverage::Review);
    }
    Ok(mapped)
}

impl<'a> Facets<'a> {
    pub fn new(evaluated: &'a Evaluated) -> Self {
        let statement = evaluated.assertion.record.statement();
        let meaning = &evaluated.meaning;
        let sources = |side: &'a Expression| {
            side.selections
                .iter()
                .map(|s| s.root.namespace())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        };
        let mut shapes = Vec::new();
        if statement.selections().any(|s| s.selector.is_some()) {
            shapes.push("structural");
        }
        if statement.selections().any(|s| s.slice.is_some()) {
            shapes.push("slice");
        }
        if [&statement.left, &statement.right]
            .iter()
            .any(|side| side.composition != Composition::Single)
        {
            shapes.push("composite");
        }
        if shapes.is_empty() {
            shapes.push("direct");
        }
        Self {
            mode: match meaning.alignment {
                Alignment::Collective => "collective",
                Alignment::Positional(_) => "positional",
            },
            left: sources(&statement.left),
            right: sources(&statement.right),
            shapes,
            targets: statement
                .selections()
                .filter_map(|s| s.selector.as_ref().map(|s| s.target.as_str()))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            roots: statement.selections().map(|s| &s.root).collect(),
            whole: meaning
                .left
                .iter()
                .chain(&meaning.right)
                .filter_map(|i| match &i.domain {
                    Domain::Id(r)
                        if i.lower.numer().bits() == 0
                            && i.upper
                                .as_ref()
                                .is_some_and(|upper| upper.numer() == upper.denom()) =>
                    {
                        Some(r)
                    }
                    _ => None,
                })
                .collect(),
        }
    }
}

pub(super) async fn insert_axes(
    generation: i64,
    assertions: &[(&Digest, &Evaluated)],
    tx: &mut Transaction<'_, Postgres>,
) -> Result<()> {
    let mut axes = Vec::new();
    for (id, evaluated) in assertions {
        let meaning = &evaluated.meaning;
        for interval in meaning.left.iter().chain(&meaning.right) {
            if let Domain::Axis {
                root,
                target,
                axis,
                at,
            } = &interval.domain
                && target == axis
                && at.is_empty()
            {
                axes.push((*id, root, axis, interval));
            }
        }
    }
    for batch in axes.chunks(512) {
        let mut query = QueryBuilder::new(
            "INSERT INTO corpus.anonymous_interval
             (generation,id,root_hash,axis_hash,lower_n,lower_d,upper_n,upper_d)
             SELECT generation,id,root_hash,axis_hash,lower_n::numeric,lower_d::numeric,upper_n::numeric,upper_d::numeric FROM (",
        );
        query.push_values(
            batch,
            |mut row, (id, root, axis, Interval { lower, upper, .. })| {
                row.push_bind(generation)
                    .push_bind(id.to_string())
                    .push_bind(reference_hash(root))
                    .push_bind(Digest::of_bytes(axis.as_str().as_bytes()).to_string())
                    .push_bind(lower.numer().to_string())
                    .push_bind(lower.denom().to_string())
                    .push_bind(upper.as_ref().map(|end| end.numer().to_string()))
                    .push_bind(upper.as_ref().map(|end| end.denom().to_string()));
            },
        );
        query.push(
            ") AS intervals(generation,id,root_hash,axis_hash,lower_n,lower_d,upper_n,upper_d)",
        );
        query.build().execute(&mut **tx).await?;
    }
    Ok(())
}
