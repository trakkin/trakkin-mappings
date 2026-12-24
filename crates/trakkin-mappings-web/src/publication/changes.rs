use std::collections::BTreeMap;

use serde::Serialize;
use trakkin_mappings_changelog::Change;
use trakkin_mappings_language::Digest;

use crate::{
    author::DraftItem,
    mappings::{Comparison, compare, pairs},
    presentation::Pair,
    response::WebResult,
    state::App,
};

#[derive(Serialize, utoipa::ToSchema)]
pub(super) struct DraftChange {
    #[schema(value_type = String)]
    key: Digest,
    change: Change,
    /// Missing if the mapping was removed from the index meanwhile.
    #[schema(required = true)]
    pair: Option<Pair>,
    findings: Vec<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct ChangeDetails {
    #[schema(value_type = String)]
    key: Digest,
    change: Change,
    #[schema(required = true)]
    comparison: Option<Comparison>,
    #[schema(required = true)]
    before: Option<String>,
    #[schema(required = true)]
    after: Option<String>,
    findings: Vec<String>,
}

pub(super) async fn list(app: &App, items: Vec<DraftItem>) -> WebResult<Vec<DraftChange>> {
    let originals = originals(app, &items).await?;
    let records = records(&items, &originals);
    let pairs = beside(&records, pairs(app, &known(&records)).await?);
    Ok(items
        .into_iter()
        .zip(pairs)
        .map(|(item, pair)| DraftChange {
            change: change(&item),
            key: item.key,
            pair,
            findings: item.findings,
        })
        .collect())
}

pub(super) async fn details(
    app: &App,
    items: Vec<DraftItem>,
    originals: &BTreeMap<Digest, String>,
) -> WebResult<Vec<ChangeDetails>> {
    let records = records(&items, originals);
    let comparisons = beside(&records, compare(app, &known(&records)).await?);
    Ok(items
        .into_iter()
        .zip(comparisons)
        .map(|(item, comparison)| ChangeDetails {
            change: change(&item),
            before: original(&item, originals).cloned(),
            key: item.key,
            comparison,
            after: item.text,
            findings: item.findings,
        })
        .collect())
}

pub(super) async fn originals(
    app: &App,
    items: &[DraftItem],
) -> WebResult<BTreeMap<Digest, String>> {
    let ids = items
        .iter()
        .filter_map(|item| item.original.clone())
        .collect::<Vec<_>>();
    Ok(app.index.record_sources(&ids).await?)
}

fn records<'a>(
    items: &'a [DraftItem],
    originals: &'a BTreeMap<Digest, String>,
) -> Vec<Option<&'a str>> {
    items
        .iter()
        .map(|item| {
            let record = item.text.as_ref().or_else(|| original(item, originals));
            record.map(String::as_str)
        })
        .collect()
}

fn known<'a>(records: &[Option<&'a str>]) -> Vec<&'a str> {
    records.iter().copied().flatten().collect()
}

/// Puts what was found for the known records beside all of them.
fn beside<T>(records: &[Option<&str>], found: Vec<T>) -> Vec<Option<T>> {
    let mut found = found.into_iter();
    records
        .iter()
        .map(|record| record.and_then(|_| found.next()))
        .collect()
}

fn original<'a>(item: &DraftItem, originals: &'a BTreeMap<Digest, String>) -> Option<&'a String> {
    originals.get(item.original.as_ref()?)
}

fn change(item: &DraftItem) -> Change {
    match (&item.original, &item.text) {
        (None, _) => Change::Added,
        (_, None) => Change::Removed,
        _ => Change::Updated,
    }
}
