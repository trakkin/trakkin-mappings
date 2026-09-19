use serde::Serialize;
use trakkin_mappings_index::BrowseRow;
use trakkin_mappings_language::{Expression, NativeRef, Selection, Value};

use crate::record::parse_record;

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Row {
    pub key: String,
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
struct SelectionView {
    #[schema(value_type = String)]
    reference: NativeRef,
    detail: String,
    additional: usize,
}

impl Row {
    pub(crate) fn mapping(row: BrowseRow) -> Self {
        Self {
            key: row.id.to_string(),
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
