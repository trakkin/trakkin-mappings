use num_traits::ToPrimitive;
use serde::Serialize;
use trakkin_mappings_index::BrowseRow;
use trakkin_mappings_language::{
    Alignment, Composition, Domain, Expression, Interval, Meaning, NativeRef, Polarity, Record,
    Selection, Value,
};
use trakkin_web::PublicUrl;

use crate::record::parse_record;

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
    Pair(Box<Pair>),
    Raw(String),
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Pair {
    left: SelectionView,
    operator: &'static str,
    right: SelectionView,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Correspondence {
    pub provenance: String,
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
}

#[derive(Serialize, utoipa::ToSchema)]
struct SelectionView {
    #[schema(value_type = String)]
    reference: NativeRef,
    detail: String,
    additional: usize,
}

#[derive(Serialize, utoipa::ToSchema)]
struct IntervalView {
    label: String,
    reference: String,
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

impl SelectionView {
    fn new(selection: &Selection, additional: usize) -> Self {
        let mut parts = Vec::new();
        if let Some(selector) = &selection.selector {
            if !selector.predicates.contains_key(&selector.target) {
                parts.push(selector.target.to_string());
            }
            for (field, predicate) in &selector.predicates {
                let value = match &predicate.value {
                    Value::Scalar(value) => value.clone(),
                    Value::Set(values) => values.join(", "),
                    Value::Range { lower, upper } => match upper {
                        Some(upper) if lower == upper => lower.clone(),
                        Some(upper) => format!("{lower}\u{2013}{upper}"),
                        None => format!("{lower}+"),
                    },
                };
                parts.push(format!("{field} {value}"));
            }
        }
        if let Some((start, end)) = &selection.slice {
            parts.push(format!("Slice {start}\u{2013}{end}"));
        }
        if selection.weight != 1 {
            parts.push(format!("Weight {}", selection.weight));
        }
        Self {
            reference: selection.root.clone(),
            detail: parts.join(" \u{00b7} "),
            additional,
        }
    }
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

pub(crate) fn correspondence(
    record: &Record,
    raw: String,
    meaning: Option<&Meaning>,
    offset: usize,
) -> Correspondence {
    let statement = record.statement();
    let selections = |expression: &Expression| {
        expression
            .selections
            .iter()
            .map(|selection| SelectionView::new(selection, 0))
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
        IntervalView {
            label: axis.map_or_else(
                || root.opaque().to_owned(),
                |axis| format!("{} \u{00b7} {axis}", root.opaque()),
            ),
            reference: root.to_string(),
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
    Correspondence {
        provenance: String::new(),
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
    }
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
        assert_eq!(pair.left.reference.as_str(), "example.left://book/A => B");
        assert_eq!(pair.left.additional, 1);
        assert_eq!(pair.operator, "!=>");
        assert_eq!(pair.right.reference.as_str(), "example.right://book/3");
        assert_eq!(pair.right.additional, 0);
        assert!(matches!(
            RowContent::mapping("unparsed".into()),
            RowContent::Raw(_)
        ));
    }
}
