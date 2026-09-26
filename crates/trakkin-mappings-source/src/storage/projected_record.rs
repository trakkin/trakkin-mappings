use anyhow::Result;
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::Record;
use crate::projection::{MediaClass, Observation, State};

#[derive(Serialize)]
pub(super) struct ProjectedRecord<'a> {
    pub key: &'a str,
    pub revision: i64,
    state: State,
    media_class: Option<MediaClass>,
    display_title: Option<String>,
    search_text: String,
    pub fields: Map<String, Value>,
    #[serde(skip)]
    pub document: Value,
}

pub(super) fn materialize<'a>(source: &str, record: &'a Record) -> Result<ProjectedRecord<'a>> {
    let (domain, id) = record.key.split_once(':').expect("validated storage key");
    let reference = format!("{source}://{domain}/{id}");
    let native = reference.parse().ok();
    let observation = native
        .as_ref()
        .and_then(|reference| Observation::project(reference, record).ok());
    let present = observation
        .as_ref()
        .filter(|observation| observation.state == State::Present);
    let titles = present
        .into_iter()
        .flat_map(|obs| obs.titles.iter().copied())
        .filter(|text| text.len() <= 1024 && !text.contains('\0'))
        .collect::<Vec<_>>();
    let search_text = titles.join(" ");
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
    let media_class = observation.as_ref().and_then(|obs| obs.media_class.clone());
    let fields = observation
        .filter(|obs| obs.state == State::Present)
        .map_or_else(Map::new, |obs| obs.fields);
    Ok(ProjectedRecord {
        key: &record.key,
        revision: record.revision,
        state,
        media_class,
        display_title,
        search_text,
        fields,
        document,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::definition;

    #[test]
    fn source_urls_survive_indexing_only_when_they_are_public() {
        use crate::{storage::catalog::NativeDocument, testing};

        testing::fixture::install();
        let source = definition("example.left").unwrap();
        let project = |url: Option<&str>| {
            let record =
                testing::record("item:1", json!({"id":1, "kind":"film", "source_url":url}));
            let row = materialize(source.namespace, &record).unwrap();
            let document: NativeDocument = serde_json::from_value(row.document).unwrap();
            document.source_url
        };
        let url = "https://example.test/item/1";
        assert_eq!(project(Some(url)).as_deref(), Some(url));
        for missing in [
            None,
            Some("javascript:alert(1)"),
            Some("https://user@example.test/1"),
        ] {
            assert!(project(missing).is_none());
        }
    }
}
