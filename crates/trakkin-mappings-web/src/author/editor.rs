use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use trakkin_mappings_language::{Coordinates, Digest, NativeRef, StatementForm};
use trakkin_mappings_source::{
    projection::{
        DimensionRole,
        alignment::{AlignmentPage, AlignmentRow},
        coordinate_label,
    },
    storage::catalog::NativeDocument,
};

use crate::{places::SEPARATOR, presentation::Entry, response::WebResult, state::App};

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
    entry: Entry,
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
    /// Names a position without coordinates.
    label: String,
    within: String,
    #[schema(required = true)]
    title: Option<String>,
    #[schema(required = true)]
    date: Option<String>,
    #[schema(required = true)]
    minutes: Option<u64>,
}

impl MappingPositions {
    pub fn new(reference: &NativeRef, page: AlignmentPage) -> Self {
        Self {
            views: page
                .views
                .into_iter()
                .map(|view| MappingPositionView {
                    context: view.context,
                    cursor: format!("{}:{}", page.revision, view.offset),
                })
                .collect(),
            rows: page
                .rows
                .into_iter()
                .map(|row| MappingPosition::new(reference, page.dimensions, row))
                .collect(),
            next: page
                .next
                .map(|offset| format!("{}:{offset}", page.revision)),
            complete: page.complete,
        }
    }
}

impl MappingPosition {
    fn new(
        reference: &NativeRef,
        dimensions: &[(&'static str, DimensionRole)],
        row: AlignmentRow,
    ) -> Self {
        let within = dimensions
            .iter()
            .filter(|(_, role)| *role == DimensionRole::Segment)
            .filter_map(|&(name, _)| Some((name, row.coordinates.get(name)?)))
            .map(|(name, value)| coordinate_label(reference, name, value))
            .collect::<Vec<_>>()
            .join(SEPARATOR);
        let details = row.detail.or(row.listing).unwrap_or_default();
        Self {
            coordinates: row.coordinates,
            context: row.context,
            label: row
                .native_id
                .or_else(|| row.reference.map(|reference| reference.to_string()))
                .unwrap_or_default(),
            within,
            title: details.titles.into_iter().next(),
            date: details.date,
            minutes: details.duration_seconds.map(|seconds| seconds.div_ceil(60)),
        }
    }
}

pub(super) fn mapping_entry(doc: &NativeDocument) -> MappingEntry {
    MappingEntry {
        entry: Entry::new(&doc.reference, Some(doc)),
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

#[cfg(test)]
mod tests {
    use trakkin_mappings_source::projection::{UnitDetails, alignment::AlignmentView};

    use super::*;

    #[test]
    fn positions_carry_their_revision_and_what_the_source_calls_them() {
        let coordinates = |values: &[(&str, &str)]| {
            let values = values.iter();
            values
                .map(|(name, value)| (name.parse().unwrap(), (*value).into()))
                .collect::<Coordinates>()
        };
        let row = |native_id: Option<&str>, coordinates| AlignmentRow {
            reference: None,
            native_id: native_id.map(str::to_owned),
            context: Coordinates::new(),
            coordinates,
            detail: Some(UnitDetails {
                titles: vec!["Pilot".into()],
                date: Some("2024-01-02".into()),
                duration_seconds: Some(1_430),
            }),
            listing: None,
        };
        let page = AlignmentPage {
            revision: 7,
            complete: false,
            dimensions: &[
                ("season", DimensionRole::Segment),
                ("episode", DimensionRole::Ordinal),
            ],
            views: vec![AlignmentView {
                context: Coordinates::new(),
                offset: 80,
            }],
            rows: vec![
                row(None, coordinates(&[("season", "1"), ("episode", "5")])),
                row(Some("item-3"), Coordinates::new()),
            ],
            next: Some("40".into()),
        };
        let reference = "example.right://item/2".parse().unwrap();
        let positions = MappingPositions::new(&reference, page);
        assert_eq!(positions.views[0].cursor, "7:80");
        assert_eq!(positions.next.as_deref(), Some("7:40"));
        assert_eq!(position_cursor("7:40"), Some((7, "40")));
        assert_eq!(position_cursor("40"), None);
        assert_eq!(positions.rows[0].within, "Season 1");
        assert_eq!(positions.rows[0].title.as_deref(), Some("Pilot"));
        assert_eq!(positions.rows[0].minutes, Some(24));
        assert_eq!(positions.rows[1].label, "item-3");
        assert!(positions.rows[1].within.is_empty());
    }
}
