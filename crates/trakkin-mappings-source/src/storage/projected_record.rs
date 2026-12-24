use anyhow::Result;
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::{Record, documents::Encoder};
use crate::{
    projection::{Item, Observation, State},
    registry::SourceDefinition,
};

#[derive(Serialize)]
pub(super) struct ProjectedRecord<'a> {
    pub key: &'a str,
    pub revision: i64,
    state: State,
    r#type: Option<&'static str>,
    first_date: Option<String>,
    display_title: Option<String>,
    search_text: String,
    pub fields: Map<String, Value>,
    #[serde(skip)]
    pub document: Vec<u8>,
    #[serde(skip)]
    pub item: Option<Item>,
}

pub(super) fn materialize<'a>(
    source: &SourceDefinition,
    record: &'a Record,
    encoder: &mut Encoder,
) -> Result<ProjectedRecord<'a>> {
    let (domain, id) = record.key.split_once(':').expect("validated storage key");
    let reference = format!("{}://{domain}/{id}", source.namespace);
    let native = reference.parse().ok();
    let observation = native
        .as_ref()
        .and_then(|reference| Observation::project(reference, record).ok());
    let present = observation
        .as_ref()
        .filter(|observation| observation.state == State::Present);
    let titles = present
        .into_iter()
        .flat_map(|obs| &obs.titles)
        .map(|title| title.text)
        .filter(|text| text.len() <= 1024 && !text.contains('\0'))
        .collect::<Vec<_>>();
    let search_text = titles.join(" ");
    let item = present
        .map(|observation| observation.item(record))
        .transpose()?
        .flatten();

    let mut document = observation
        .as_ref()
        .map(serde_json::to_value)
        .transpose()?
        .unwrap_or_else(|| {
            json!({
                "reference": reference, "revision": record.revision, "state": State::Invalid,
            })
        });
    let display_title = titles.first().map(|title| (*title).to_owned());
    if let Some(title) = &display_title {
        document["display_title"] = json!(title);
    }
    let state = observation.as_ref().map_or(State::Invalid, |obs| obs.state);
    let r#type = present.and_then(|obs| Some(source.projection.type_label(obs.kind?)));
    let first_date = present.and_then(|obs| {
        obs.first_date
            .clone()
            .or_else(|| Some(format!("{}-01-01", obs.year?)))
    });
    let fields = observation
        .filter(|obs| obs.state == State::Present)
        .map_or_else(Map::new, |obs| obs.fields);
    Ok(ProjectedRecord {
        key: &record.key,
        revision: record.revision,
        state,
        r#type,
        first_date,
        display_title,
        search_text,
        fields,
        document: encoder.encode(document)?,
        item,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::definition;

    #[test]
    fn optional_source_urls_survive_indexing_without_changing_matching_inputs() {
        use crate::{storage::documents::Decoder, testing};

        testing::fixture::install();
        let source = definition("example.left").unwrap();
        let project = |url: Option<&str>| {
            let record =
                testing::record("item:1", json!({"id":1, "kind":"film", "source_url":url}));
            let row = materialize(source, &record, &mut Encoder::new().unwrap()).unwrap();
            let document = Decoder::default().decode(&row.document).unwrap();
            (document.source_url, row.item)
        };
        let url = "https://example.test/item/1";
        let (link, item) = project(Some(url));
        assert_eq!(link.as_deref(), Some(url));
        assert!(item.is_some());
        for missing in [
            None,
            Some("javascript:alert(1)"),
            Some("https://user@example.test/1"),
        ] {
            let (link, other) = project(missing);
            assert!(link.is_none());
            assert_eq!(other, item);
        }
    }

    #[test]
    fn projected_fields_and_matching_inputs_are_independent() {
        crate::testing::fixture::install();
        let source = definition("example.left").unwrap();
        let project = |title, tags| {
            let record = crate::testing::record(
                "item:1",
                json!({"id":1,"kind":"show","title":title,"format":"TV","tags":tags,"episodes":12}),
            );
            let row = materialize(source, &record, &mut Encoder::new().unwrap()).unwrap();
            (Value::Object(row.fields), row.item.unwrap())
        };
        let (fields, mut item) = project("Spider-Man", json!(["live"]));
        let (retagged, mut updated) = project("Spider-Man", json!(["animation"]));
        let (_, mut renamed) = project("Spider Man", json!(["live"]));
        assert_eq!(
            fields,
            json!({"title":"Spider-Man","format":"TV","episode_count":12})
        );
        assert_eq!(retagged, fields);
        assert_eq!(item.facts["tags"], json!(["live"]));
        assert_eq!(updated.facts["tags"], json!(["animation"]));
        item.facts.clear();
        updated.facts.clear();
        renamed.facts.clear();
        assert_eq!(item, updated);
        assert_ne!(item, renamed);
    }
}
