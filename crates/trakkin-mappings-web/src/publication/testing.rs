use std::sync::{Arc, Mutex};

use anyhow::Result;
use trakkin_mappings_corpus::{Corpus, Location};
use trakkin_mappings_language::parse_record;

use super::{Checkout, Upstream};
use crate::{author::DraftItem, github::Repository};

pub(super) fn local(repository: Repository, location: Location, corpus: Corpus) -> Upstream {
    Upstream {
        cache: corpus.location().repository().into(),
        repository,
        corpus: Arc::new(Mutex::new(Some(Checkout { location, corpus }))),
    }
}

pub(super) fn item(text: &str) -> Result<DraftItem> {
    Ok(DraftItem {
        key: parse_record(text, Default::default())?.assertion_id(),
        original: None,
        expected: None,
        text: Some(text.into()),
        findings: vec![],
        proposal: None,
    })
}
