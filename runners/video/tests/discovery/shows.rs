use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

use serde::Deserialize;
use serde_json::{Value, json};
use trakkin_mappings_corpus::{Corpus, testing::Repository};
use trakkin_mappings_source::testing::{Database, publish_source};

use super::initialize_collection;
use crate::RUNNER;

/// Entries that belong together or only seem to, with the parts of their records that discovery
/// reads and the mappings that people checked.
#[derive(Deserialize)]
struct Show {
    about: String,
    records: BTreeMap<String, BTreeMap<String, Value>>,
    mappings: BTreeSet<String>,
}

impl Show {
    fn load() -> BTreeMap<String, Self> {
        fs::read_dir(format!("{}/tests/discovery/shows", RUNNER.directory))
            .unwrap()
            .map(|file| {
                let path = file.unwrap().path();
                let name = path.file_stem().unwrap().to_string_lossy().into_owned();
                let show = serde_json::from_slice(&fs::read(&path).unwrap());
                (name, show.unwrap())
            })
            .collect()
    }

    fn contains(&self, reference: &str) -> bool {
        let (source, path) = reference.split_once("://").unwrap();
        self.records
            .get(source)
            .is_some_and(|records| records.contains_key(&path.replace('/', ":")))
    }
}

/// Takes all shows at once, so that none of them may be mistaken for another.
#[test]
fn difficult_shows_get_the_right_mappings() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let shows = Show::load();
    let database = Database::start();
    let url = database.url.as_str();
    for source in RUNNER.sources {
        let records = shows
            .values()
            .filter_map(|show| show.records.get(source.namespace))
            .flatten()
            .map(|(key, payload)| {
                let parent = payload.get("parent");
                let metadata = parent.map_or(json!({}), |parent| json!({"parent": parent}));
                (key.as_str(), payload.clone(), metadata)
            })
            .collect::<Vec<_>>();
        publish_source(url, source.namespace, source.domains, &records);
    }
    let fixture = Repository::init();
    initialize_collection(&fixture);
    RUNNER.cli(url)(&[
        "discovery",
        "commit",
        "--corpus",
        fixture.root().to_str().unwrap(),
    ]);

    let mut corpus = Corpus::local_inferred(fixture.git.clone(), "refs/heads/main").unwrap();
    let snapshot = corpus.refresh().unwrap();
    let mut mistakes = String::new();
    for (name, show) in &shows {
        let found = snapshot
            .assertions(None, usize::MAX)
            .filter(|(_, assertion)| {
                let mut selections = assertion.record.statement().selections();
                selections.any(|selection| show.contains(selection.root.as_str()))
            })
            .map(|(_, assertion)| assertion.record.canonical_statement())
            .collect::<BTreeSet<_>>();
        if found != show.mappings {
            mistakes += &format!("\n{name}: {}\n", show.about);
        }
        for missing in show.mappings.difference(&found) {
            mistakes += &format!("- {missing}\n");
        }
        for unexpected in found.difference(&show.mappings) {
            mistakes += &format!("+ {unexpected}\n");
        }
    }
    assert!(mistakes.is_empty(), "{mistakes}");
}
