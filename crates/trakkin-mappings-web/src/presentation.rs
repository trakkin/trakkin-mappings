use std::collections::BTreeMap;

use num_traits::ToPrimitive;
use serde::Serialize;
use trakkin_mappings_index::BrowseRow;
use trakkin_mappings_language::{
    Alignment, Composition, Domain, Expression, Interval, Meaning, NativeRef, Polarity, Record,
    Selection, Statement, Value,
};
use trakkin_mappings_source::storage::catalog::{NativeDocument, NativeEntry};
use trakkin_web::PublicUrl;

use crate::{author::ComposeQuery, record::parse_record, response::WebResult, state::App};

pub(crate) const SEGMENT_PAGE_SIZE: usize = 40;

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Row {
    pub key: String,
    pub href: String,
    pub content: RowContent,
    pub detail: String,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RowContent {
    Entry(Entry),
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
    pub source_url: Option<String>,
    #[schema(required = true)]
    pub image: Option<String>,
    pub icon: &'static str,
    pub kind: String,
    pub year: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Correspondence {
    pub provenance: String,
    #[schema(required = true)]
    pub edit: Option<ComposeQuery>,
    pub label: &'static str,
    structural: bool,
    operator: &'static str,
    relation: &'static str,
    alignment_label: &'static str,
    left_mode: &'static str,
    right_mode: &'static str,
    left: Vec<SelectionView>,
    right: Vec<SelectionView>,
    segments: Vec<SegmentView>,
    #[schema(required = true)]
    overview: Option<(Vec<Band>, Vec<Band>)>,
    #[schema(required = true)]
    collective: Option<(Vec<IntervalView>, Vec<IntervalView>)>,
    #[schema(required = true)]
    coverage: Option<(usize, usize)>,
    pub remaining: bool,
    positional: bool,
    #[schema(required = true)]
    pub more: Option<String>,
    raw: String,
    annotations: Vec<String>,
    warnings: Vec<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct SelectionView {
    media: Entry,
    detail: String,
    additional: usize,
}

#[derive(Serialize, utoipa::ToSchema)]
struct IntervalView {
    label: String,
    reference: String,
    #[schema(required = true)]
    source_url: Option<String>,
    extent: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct SegmentView {
    number: usize,
    origin: IntervalView,
    target: IntervalView,
}

#[derive(Serialize, utoipa::ToSchema)]
struct Band {
    percent: f64,
    number: usize,
    label: String,
}

impl Row {
    pub(crate) fn native(doc: &NativeDocument, href: String) -> Self {
        Self {
            key: doc.reference.to_string(),
            href,
            content: RowContent::Entry(Entry::new(&doc.reference, Some(doc))),
            detail: String::new(),
        }
    }

    pub(crate) fn mapping(row: BrowseRow, public_url: &PublicUrl, params: &[(&str, &str)]) -> Self {
        Self {
            key: row.id.to_string(),
            href: public_url.href(&format!("/mapping/{}", row.id), params),
            content: RowContent::mapping(row.source),
            detail: row.shapes.join(" / "),
        }
    }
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
                media: Entry::resolve(roots[0], entries),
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
        [&self.left.media, &self.right.media]
            .into_iter()
            .max_by_key(|entry| (entry.image.is_some(), !entry.title.is_empty()))
            .expect("two sides")
    }

    fn parse(text: &str) -> Option<Self> {
        let record = parse_record(text).ok()?;
        let statement = record.statement();
        let side = |expression: &Expression| {
            let (first, rest) = expression.selections.split_first()?;
            Some(SelectionView::new(first, rest.len(), None))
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
        let kind = document
            .and_then(|doc| doc.kind.as_deref())
            .unwrap_or_default()
            .replace('_', " ");
        Self {
            reference: reference.clone(),
            title,
            source_url: document.and_then(NativeDocument::source_link),
            image: document.and_then(NativeDocument::image),
            icon: match document.and_then(|doc| doc.media_class.as_deref()) {
                Some("print") => "book",
                Some("video") => "film",
                _ => "image",
            },
            kind,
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
    fn new(selection: &Selection, additional: usize, entry: Option<&NativeEntry>) -> Self {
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
        if let Some(entry) = entry
            && entry.document.is_none()
        {
            parts.push(entry.state.into());
        }
        Self {
            media: Entry::new(
                &selection.root,
                entry.and_then(|entry| entry.document.as_ref()),
            ),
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
) -> WebResult<BTreeMap<NativeRef, NativeEntry>> {
    let mut endpoints = Vec::new();
    for row in rows {
        if let RowContent::Pair(pair) = row {
            endpoints.extend([&mut pair.left.media, &mut pair.right.media]);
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
    Ok(metadata)
}

fn bands<'a>(intervals: impl Iterator<Item = &'a Interval>, offset: usize) -> Vec<Band> {
    let lengths = intervals
        .map(|interval| {
            (
                interval,
                interval
                    .upper
                    .as_ref()
                    .and_then(|end| (end - &interval.lower).to_f64())
                    .unwrap_or(0.0),
            )
        })
        .collect::<Vec<_>>();
    let total: f64 = lengths.iter().map(|(_, length)| length).sum();
    lengths
        .into_iter()
        .enumerate()
        .map(|(index, (interval, length))| {
            let number = offset + index + 1;
            Band {
                percent: if total > 0.0 {
                    100.0 * length / total
                } else {
                    0.0
                },
                number,
                label: format!(
                    "Segment {number}: [{}\u{2026}{})",
                    interval.lower,
                    interval
                        .upper
                        .as_ref()
                        .map_or_else(|| "\u{221e}".into(), ToString::to_string)
                ),
            }
        })
        .collect()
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

pub(crate) async fn correspondence(
    app: &App,
    record: &Record,
    raw: String,
    meaning: Option<&Meaning>,
    offset: usize,
) -> WebResult<Correspondence> {
    let statement = record.statement();
    let refs: Vec<_> = statement.selections().map(|s| s.root.clone()).collect();
    let metadata = app.catalog.lookup(&refs).await?;
    let selections = |expression: &Expression| {
        expression
            .selections
            .iter()
            .map(|selection| SelectionView::new(selection, 0, metadata.get(&selection.root)))
            .collect()
    };
    let composition = |mode| match mode {
        Composition::Single => "Single selection",
        Composition::Ordered => "Ordered selections",
        Composition::Collective => "Collective selections",
    };
    let interval = |interval: &Interval| {
        let (root, axis) = match &interval.domain {
            Domain::Id(reference) => (reference, None),
            Domain::Axis { root, axis, .. } => (root, Some(axis.as_str())),
            Domain::Point { root, target, .. } => (root, Some(target.as_str())),
        };
        let document = metadata.get(root).and_then(|entry| entry.document.as_ref());
        let title = document
            .and_then(|doc| doc.titles.first())
            .map_or(root.opaque(), String::as_str);
        IntervalView {
            label: axis.map_or_else(
                || title.to_owned(),
                |axis| format!("{title} \u{00b7} {axis}"),
            ),
            reference: root.to_string(),
            source_url: document.and_then(NativeDocument::source_link),
            extent: format!(
                "[{}\u{2026}{})",
                interval.lower,
                interval
                    .upper
                    .as_ref()
                    .map_or_else(|| "\u{221e}".into(), ToString::to_string)
            ),
        }
    };
    let structural = [&statement.left, &statement.right].iter().any(|expr| {
        expr.composition != Composition::Single
            || expr.selections.iter().any(|selection| {
                selection.selector.is_some() || selection.slice.is_some() || selection.weight != 1
            })
    });
    let mut overview = None;
    let mut collective = None;
    let (segments, remaining) = match meaning.map(|meaning| &meaning.alignment) {
        Some(Alignment::Positional(fragments)) => {
            let page = fragments.iter().skip(offset).take(SEGMENT_PAGE_SIZE);
            if structural
                && page.clone().next().is_some()
                && page.clone().all(|f| f.origin.upper.is_some())
            {
                overview = Some((
                    bands(page.clone().map(|fragment| &fragment.origin), offset),
                    bands(page.clone().map(|fragment| &fragment.target), offset),
                ));
            }
            let segments = page
                .enumerate()
                .map(|(index, f)| SegmentView {
                    number: offset + index + 1,
                    origin: interval(&f.origin),
                    target: interval(&f.target),
                })
                .collect();
            (
                segments,
                fragments.len().saturating_sub(offset) > SEGMENT_PAGE_SIZE,
            )
        }
        Some(Alignment::Collective) => {
            if let Some(meaning) = meaning {
                collective = Some((
                    meaning
                        .left
                        .iter()
                        .take(SEGMENT_PAGE_SIZE)
                        .map(interval)
                        .collect(),
                    meaning
                        .right
                        .iter()
                        .take(SEGMENT_PAGE_SIZE)
                        .map(interval)
                        .collect(),
                ));
            }
            (Vec::new(), false)
        }
        None => (Vec::new(), false),
    };
    Ok(Correspondence {
        provenance: String::new(),
        edit: None,
        label: "Reviewed assertion",
        operator: statement.operator.as_str(),
        relation: relationship(statement.operator.as_str()),
        structural,
        alignment_label: if statement.operator.polarity == Polarity::Reject {
            "Denied alignment"
        } else {
            "Resolved alignment"
        },
        left_mode: composition(statement.left.composition),
        right_mode: composition(statement.right.composition),
        left: selections(&statement.left),
        right: selections(&statement.right),
        coverage: meaning.map(|m| (m.left.len(), m.right.len())),
        segments,
        overview,
        collective,
        remaining,
        positional: meaning
            .is_some_and(|value| matches!(value.alignment, Alignment::Positional(_))),
        more: None,
        raw,
        annotations: record
            .metadata()
            .annotations
            .iter()
            .map(ToString::to_string)
            .collect(),
        warnings: Vec::new(),
    })
}

pub(crate) fn diagnostics(
    view: &mut Correspondence,
    warnings: &[trakkin_mappings_language::Diagnostic],
) {
    view.warnings = warnings.iter().map(ToString::to_string).collect();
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
            pair.left.media.reference.as_str(),
            "example.left://book/A => B"
        );
        assert_eq!(pair.left.additional, 1);
        assert_eq!(pair.operator, "!=>");
        assert_eq!(
            pair.right.media.reference.as_str(),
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
