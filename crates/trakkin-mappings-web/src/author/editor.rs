use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use trakkin_mappings_language::{Coordinates, Digest, NativeRef, StatementForm};
use trakkin_mappings_source::{
    projection::{
        DimensionRole, UnitDetails,
        alignment::{AlignmentPage, AlignmentRow},
    },
    storage::catalog::NativeDocument,
};

use crate::{presentation, response::WebResult, state::App};

#[derive(Default, Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct EditContext {
    pub(super) version: i64,
    #[schema(value_type = Option<String>, required = true)]
    pub(super) original: Option<Digest>,
    #[schema(value_type = Option<String>, required = true)]
    pub(super) expected: Option<Digest>,
    #[schema(value_type = Option<String>, required = true)]
    pub(super) draft: Option<Digest>,
    #[schema(value_type = Option<String>, required = true)]
    pub(super) suggestion: Option<Digest>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct MappingDraft {
    pub(super) text: String,
    #[schema(required = true)]
    pub(super) form: Option<StatementForm>,
    pub(super) entries: BTreeMap<String, MappingEntry>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct MappingEntry {
    #[schema(value_type = String)]
    reference: NativeRef,
    title: String,
    detail: String,
    #[schema(required = true)]
    image: Option<String>,
    #[schema(required = true)]
    link: Option<String>,
    parts: Vec<MappingPart>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct MappingPart {
    target: String,
    fields: Vec<MappingField>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct MappingField {
    name: &'static str,
    role: DimensionRole,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct MappingPositions {
    views: Vec<MappingPositionView>,
    rows: Vec<MappingPosition>,
    #[schema(required = true)]
    next: Option<String>,
    complete: bool,
}

#[derive(Serialize, utoipa::ToSchema)]
struct MappingPositionView {
    #[schema(value_type = BTreeMap<String, String>)]
    context: Coordinates,
    cursor: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct MappingPosition {
    #[schema(value_type = BTreeMap<String, String>)]
    coordinates: Coordinates,
    #[schema(value_type = BTreeMap<String, String>)]
    context: Coordinates,
    label: String,
    detail: String,
}

impl From<AlignmentPage> for MappingPositions {
    fn from(page: AlignmentPage) -> Self {
        Self {
            views: page
                .views
                .into_iter()
                .map(|view| MappingPositionView {
                    context: view.context,
                    cursor: format!("{}:{}", page.revision, view.offset),
                })
                .collect(),
            rows: page.rows.into_iter().map(MappingPosition::from).collect(),
            next: page
                .next
                .map(|offset| format!("{}:{offset}", page.revision)),
            complete: page.complete,
        }
    }
}

impl From<AlignmentRow> for MappingPosition {
    fn from(row: AlignmentRow) -> Self {
        let label = row
            .context
            .iter()
            .chain(&row.coordinates)
            .map(|(name, value)| format!("{name} {value}"))
            .collect::<Vec<_>>()
            .join(" \u{00b7} ");
        let label = if label.is_empty() {
            row.native_id
                .or_else(|| row.reference.map(|reference| reference.to_string()))
                .unwrap_or_else(|| "Observed member".into())
        } else {
            label
        };
        Self {
            coordinates: row.coordinates,
            context: row.context,
            label,
            detail: row
                .detail
                .or(row.listing)
                .as_ref()
                .map(describe)
                .unwrap_or_default(),
        }
    }
}

pub(super) fn mapping_entry(doc: &NativeDocument) -> MappingEntry {
    let entry = presentation::Entry::new(&doc.reference, Some(doc));
    MappingEntry {
        detail: entry.metadata(),
        reference: entry.reference,
        title: entry.title,
        image: entry.image,
        link: entry.source_url,
        parts: doc
            .targets
            .iter()
            .map(|target| MappingPart {
                target: target.clone(),
                fields: doc
                    .target(target)
                    .iter()
                    .flat_map(|target| target.dimensions)
                    .map(|&(name, role)| MappingField { name, role })
                    .collect(),
            })
            .collect(),
    }
}

pub(super) async fn entries<'a>(
    app: &App,
    references: impl IntoIterator<Item = &'a str>,
) -> WebResult<BTreeMap<String, MappingEntry>> {
    let references = references
        .into_iter()
        .filter_map(|reference| reference.parse::<NativeRef>().ok())
        .collect::<Vec<_>>();
    Ok(app
        .catalog
        .lookup(&references.iter().collect::<Vec<_>>())
        .await?
        .into_values()
        .filter_map(|entry| entry.document)
        .map(|doc| (doc.reference.to_string(), mapping_entry(&doc)))
        .collect())
}

pub(super) fn position_cursor(cursor: &str) -> Option<(i64, &str)> {
    let (revision, offset) = cursor.split_once(':').filter(|_| cursor.len() <= 64)?;
    Some((revision.parse().ok()?, offset))
}

fn describe(details: &UnitDetails) -> String {
    let titles = (!details.titles.is_empty()).then(|| details.titles.join(" / "));
    let duration = details
        .duration_seconds
        .map(|seconds| format!("{} min", seconds.div_ceil(60)));
    titles
        .into_iter()
        .chain(details.date.clone())
        .chain(duration)
        .collect::<Vec<_>>()
        .join(" \u{00b7} ")
}

#[cfg(test)]
mod tests {
    use trakkin_mappings_source::projection::alignment::AlignmentView;

    use super::*;

    #[test]
    fn mapping_entries_only_link_to_present_documents() {
        let mut doc: NativeDocument = serde_json::from_value(serde_json::json!({
            "reference": "example.left://item/1", "revision": 1, "state": "present",
            "source_url": "https://example.test/item/1"
        }))
        .unwrap();
        assert_eq!(mapping_entry(&doc).link, doc.source_url);
        doc.state = trakkin_mappings_source::projection::State::Deleted;
        assert!(mapping_entry(&doc).link.is_none());
    }

    #[test]
    fn positions_carry_their_revision_and_readable_labels() {
        let positions = MappingPositions::from(AlignmentPage {
            revision: 7,
            complete: false,
            views: vec![AlignmentView {
                context: Coordinates::new(),
                offset: 80,
            }],
            rows: vec![AlignmentRow {
                reference: None,
                native_id: Some("item-3".into()),
                context: Coordinates::new(),
                coordinates: Coordinates::new(),
                detail: Some(UnitDetails {
                    titles: vec!["Pilot".into()],
                    date: Some("2024-01-02".into()),
                    duration_seconds: Some(1_430),
                }),
                listing: None,
            }],
            next: Some("40".into()),
        });
        assert_eq!(positions.views[0].cursor, "7:80");
        assert_eq!(positions.next.as_deref(), Some("7:40"));
        assert_eq!(position_cursor("7:40"), Some((7, "40")));
        assert_eq!(position_cursor("40"), None);
        assert_eq!(positions.rows[0].label, "item-3");
        assert_eq!(
            positions.rows[0].detail,
            "Pilot \u{00b7} 2024-01-02 \u{00b7} 24 min"
        );
    }
}
