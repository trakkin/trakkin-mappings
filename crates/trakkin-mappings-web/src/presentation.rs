use std::collections::BTreeMap;

use serde::Serialize;
use trakkin_mappings_language::{
    Expression, Interval, Meaning, NativeRef, Operator, Polarity, Relation, Statement,
};
use trakkin_mappings_source::{
    projection::matching_title, registry::registered, storage::catalog::NativeDocument,
};

use crate::places::{Entries, Place};

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct SourceLabel {
    name: &'static str,
    #[schema(required = true)]
    icon_url: Option<&'static str>,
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
    pub kind: String,
    pub year: String,
}

/// The entries that a mapping connects, and which of their positions.
#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Pair {
    pub left: Vec<MappedEntry>,
    pub operator: &'static str,
    pub relation: &'static str,
    pub right: Vec<MappedEntry>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct MappedEntry {
    pub entry: Entry,
    pub places: Vec<Place>,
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

    pub fn resolve(reference: &NativeRef, entries: &Entries) -> Self {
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

impl Pair {
    pub fn new(statement: &Statement, meaning: Option<&Meaning>, entries: &Entries) -> Self {
        let side = |expression: &Expression, intervals: Option<&Vec<Interval>>| {
            let mut side = Vec::<MappedEntry>::new();
            for selection in &expression.selections {
                let root = &selection.root;
                if side.iter().any(|mapped| &mapped.entry.reference == root) {
                    continue;
                }
                let intervals = intervals.into_iter().flatten();
                side.push(MappedEntry {
                    entry: Entry::resolve(root, entries),
                    places: intervals
                        .filter(|interval| interval.domain.root() == root)
                        .filter_map(|interval| Place::new(interval, entries))
                        .collect(),
                });
            }
            side
        };
        Self {
            left: side(&statement.left, meaning.map(|meaning| &meaning.left)),
            operator: statement.operator.as_str(),
            relation: relation(statement.operator),
            right: side(&statement.right, meaning.map(|meaning| &meaning.right)),
        }
    }
}

fn relation(operator: Operator) -> &'static str {
    match (operator.relation, operator.polarity) {
        (Relation::Eq, Polarity::Assert) => "Equivalent",
        (Relation::Implies, Polarity::Assert) => "Implies",
        (Relation::Eq, Polarity::Reject) => "Not equivalent",
        (Relation::Implies, Polarity::Reject) => "Doesn't imply",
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
    use trakkin_mappings_source::projection::State;

    use super::*;

    #[test]
    fn entries_keep_the_reference_separate_and_only_use_public_https_urls() {
        let mut doc: NativeDocument = serde_json::from_value(serde_json::json!({
            "reference": "example.left://book/1", "revision": 1, "state": "present",
            "display_title": "The illustrated edition", "titles": ["Another name"],
            "image_url": "https://example.test/1.jpg"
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
        doc.source_url = Some("https://example.test/1".into());
        assert_eq!(
            Entry::new(&doc.reference, Some(&doc)).source_url,
            doc.source_url
        );
        doc.state = State::Deleted;
        assert!(Entry::new(&doc.reference, Some(&doc)).source_url.is_none());
        doc.display_title = Some(doc.reference.to_string());
        doc.titles.clear();
        doc.image_url = Some("file:///missing.jpg".into());
        let entry = Entry::new(&doc.reference, Some(&doc));
        assert!(entry.title.is_empty());
        assert_eq!(entry.reference.as_str(), doc.reference.as_str());
        assert!(entry.image.is_none());
    }
}
