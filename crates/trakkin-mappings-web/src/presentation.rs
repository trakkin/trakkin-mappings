use std::collections::BTreeMap;

use serde::Serialize;
use trakkin_mappings_language::{Expression, NativeRef, Selection, Statement, Value};
use trakkin_mappings_source::{
    projection::matching_title,
    registry::registered,
    storage::catalog::{NativeDocument, NativeEntry},
};

use crate::{record::parse_record, response::WebResult, state::App};

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct SourceLabel {
    name: &'static str,
    #[schema(required = true)]
    icon_url: Option<&'static str>,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RowContent {
    Pair(Box<Pair>),
    Raw(String),
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Pair {
    left: SelectionView,
    pub operator: &'static str,
    right: SelectionView,
}

#[derive(Clone, Serialize, utoipa::ToSchema)]
pub(crate) struct Entry {
    #[schema(value_type = String)]
    pub reference: NativeRef,
    pub title: String,
    #[schema(required = true)]
    pub other_title: Option<String>,
    #[schema(required = true)]
    pub source_url: Option<String>,
    #[schema(required = true)]
    pub image: Option<String>,
    pub icon: &'static str,
    pub kind: String,
    pub year: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct SelectionView {
    entry: Entry,
    detail: String,
    additional: usize,
}

impl Pair {
    pub(crate) fn entries(
        statement: &Statement,
        entries: &BTreeMap<NativeRef, NativeEntry>,
    ) -> Self {
        let side = |expression: &Expression| {
            let mut roots = expression
                .selections
                .iter()
                .map(|selection| &selection.root)
                .collect::<Vec<_>>();
            roots.sort_unstable();
            roots.dedup();
            SelectionView {
                entry: Entry::resolve(roots[0], entries),
                detail: String::new(),
                additional: roots.len() - 1,
            }
        };
        Self {
            left: side(&statement.left),
            operator: statement.operator.as_str(),
            right: side(&statement.right),
        }
    }

    pub(crate) fn primary(&self) -> &Entry {
        [&self.left.entry, &self.right.entry]
            .into_iter()
            .max_by_key(|entry| (entry.image.is_some(), !entry.title.is_empty()))
            .expect("two sides")
    }

    fn parse(text: &str) -> Option<Self> {
        let record = parse_record(text).ok()?;
        let statement = record.statement();
        let side = |expression: &Expression| {
            let (first, rest) = expression.selections.split_first()?;
            Some(SelectionView::new(first, rest.len()))
        };
        Some(Self {
            left: side(&statement.left)?,
            operator: statement.operator.as_str(),
            right: side(&statement.right)?,
        })
    }
}

impl RowContent {
    pub fn mapping(text: String) -> Self {
        match Pair::parse(&text) {
            Some(pair) => Self::Pair(Box::new(pair)),
            None => Self::Raw(text),
        }
    }
}

impl Entry {
    pub fn matching(document: &NativeDocument, term: &str) -> Self {
        let mut entry = Self::new(&document.reference, Some(document));
        let words = matching_title(term);
        let found = |title: &String| {
            let title = matching_title(title);
            let mut words = words.split(' ').filter(|word| !word.is_empty()).peekable();
            words.peek().is_some()
                && words.all(|word| title.split(' ').any(|other| other.starts_with(word)))
        };
        if !found(&entry.title)
            && let Some(title) = document.titles.iter().find(|title| found(title))
        {
            entry.other_title = Some(title.clone());
        }
        entry
    }

    pub fn new(reference: &NativeRef, document: Option<&NativeDocument>) -> Self {
        let title = document
            .and_then(|doc| {
                doc.display_title
                    .iter()
                    .chain(&doc.titles)
                    .find(|title| !title.trim().is_empty() && title.as_str() != reference.as_str())
            })
            .cloned()
            .unwrap_or_default();
        let known = matching_title(&title);
        let other_title = document
            .into_iter()
            .flat_map(|doc| &doc.titles)
            .find(|other| {
                let other = matching_title(other);
                !other.is_empty() && other != known
            })
            .cloned();
        Self {
            reference: reference.clone(),
            title,
            other_title,
            source_url: document.and_then(NativeDocument::source_link),
            image: document.and_then(NativeDocument::image),
            icon: match document.and_then(|doc| doc.media_class.as_deref()) {
                Some("print") => "book",
                Some("video") => "film",
                _ => "image",
            },
            kind: document
                .and_then(NativeDocument::type_label)
                .unwrap_or_default()
                .to_owned(),
            year: document
                .and_then(|doc| doc.year)
                .map(|year| year.to_string())
                .unwrap_or_default(),
        }
    }

    pub fn resolve(reference: &NativeRef, entries: &BTreeMap<NativeRef, NativeEntry>) -> Self {
        Self::new(
            reference,
            entries
                .get(reference)
                .and_then(|entry| entry.document.as_ref()),
        )
    }

    pub fn metadata(&self) -> String {
        [self.kind.as_str(), self.year.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" \u{00b7} ")
    }
}

impl SelectionView {
    fn new(selection: &Selection, additional: usize) -> Self {
        let mut parts = Vec::new();
        if let Some(selector) = &selection.selector {
            if !selector.predicates.contains_key(&selector.target) {
                parts.push(selector.target.to_string());
            }
            for (field, predicate) in &selector.predicates {
                parts.push(format!("{field} {}", value(&predicate.value)));
            }
        }
        if let Some((start, end)) = &selection.slice {
            parts.push(format!("Slice {start}\u{2013}{end}"));
        }
        if selection.weight != 1 {
            parts.push(format!("Weight {}", selection.weight));
        }
        Self {
            entry: Entry::new(&selection.root, None),
            detail: parts.join(" \u{00b7} "),
            additional,
        }
    }
}

pub(crate) fn value(value: &Value) -> String {
    match value {
        Value::Scalar(value) => value.clone(),
        Value::Set(values) => values.join(", "),
        Value::Range { lower, upper } => match upper {
            Some(upper) if lower == upper => lower.clone(),
            Some(upper) => format!("{lower}\u{2013}{upper}"),
            None => format!("{lower}+"),
        },
    }
}

pub(crate) async fn enrich_mappings<'a>(
    app: &App,
    rows: impl Iterator<Item = &'a mut RowContent>,
) -> WebResult<()> {
    let mut endpoints = Vec::new();
    for row in rows {
        if let RowContent::Pair(pair) = row {
            endpoints.extend([&mut pair.left.entry, &mut pair.right.entry]);
        }
    }
    let mut references = endpoints
        .iter()
        .map(|item| item.reference.clone())
        .collect::<Vec<_>>();
    references.sort_unstable();
    references.dedup();
    let metadata = app.catalog.lookup(&references).await?;
    for entry in endpoints {
        *entry = Entry::resolve(&entry.reference, &metadata);
    }
    Ok(())
}

pub(crate) fn relationship(operator: &str) -> &'static str {
    match operator {
        "<=>" => "Equivalent",
        "=>" => "Left implies right",
        "!<=>" => "Not equivalent",
        "!=>" => "Left does not imply right",
        _ => "Unknown relationship",
    }
}

pub(crate) fn source_labels() -> BTreeMap<&'static str, SourceLabel> {
    registered()
        .iter()
        .map(|source| {
            let label = SourceLabel {
                name: source
                    .attribution
                    .map_or(source.namespace, |attribution| attribution.name),
                icon_url: source.icon_url,
            };
            (source.namespace, label)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_summary_distinguishes_parts_of_the_same_entry() {
        let pair = Pair::parse("a://show/1 :: episode(episode=1..24) <=> b://show/1").unwrap();
        assert!(pair.left.detail.contains("episode"));
        assert!(pair.left.detail.contains("24"));
        assert_ne!(pair.left.detail, pair.right.detail);
    }

    #[test]
    fn mapping_summary_preserves_opaque_ids_and_group_sizes() {
        let pair = Pair::parse(
            r#"["example.left://book/A => B", example.left://book/2] !=> example.right://book/3"#,
        )
        .unwrap();
        assert_eq!(
            pair.left.entry.reference.as_str(),
            "example.left://book/A => B"
        );
        assert_eq!(pair.left.additional, 1);
        assert_eq!(pair.operator, "!=>");
        assert_eq!(
            pair.right.entry.reference.as_str(),
            "example.right://book/3"
        );
        assert_eq!(pair.right.additional, 0);
        assert!(matches!(
            RowContent::mapping("unparsed".into()),
            RowContent::Raw(_)
        ));
    }

    #[test]
    fn entries_keep_the_reference_separate_and_only_use_public_https_urls() {
        let mut doc: NativeDocument = serde_json::from_value(serde_json::json!({
            "reference": "example.left://book/1", "revision": 1, "state": "present",
            "display_title": "The illustrated edition", "titles": ["Another name"],
            "image_url": "https://example.test/1.jpg", "media_class": "print"
        }))
        .unwrap();
        let entry = Entry::new(&doc.reference, Some(&doc));
        assert_eq!(entry.title, "The illustrated edition");
        assert_eq!(entry.reference, doc.reference);
        assert_eq!(entry.image.as_deref(), Some("https://example.test/1.jpg"));
        assert!(entry.source_url.is_none());
        for invalid in [
            "javascript:alert(1)",
            "//example.test/1",
            "http://example.test/1",
            "https://user@example.test/1",
        ] {
            doc.source_url = Some(invalid.into());
            assert!(Entry::new(&doc.reference, Some(&doc)).source_url.is_none());
        }
        doc.display_title = Some(doc.reference.to_string());
        doc.titles.clear();
        doc.image_url = Some("file:///missing.jpg".into());
        let entry = Entry::new(&doc.reference, Some(&doc));
        assert!(entry.title.is_empty());
        assert_eq!(entry.reference.as_str(), doc.reference.as_str());
        assert!(entry.image.is_none());
        assert_eq!(entry.icon, "book");
    }
}
