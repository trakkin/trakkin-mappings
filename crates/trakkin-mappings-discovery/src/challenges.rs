use std::collections::BTreeMap;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use trakkin_mappings_corpus::{Edit, Patch, Snapshot};
use trakkin_mappings_language::{Digest, NativeRef, domain_digest};

use crate::{Action, Options, proposals::review_scope, semantics::Engine};

#[derive(Clone, Copy)]
pub enum Resolution {
    Adopt,
    Retire,
}

#[derive(Deserialize, Serialize)]
pub struct Challenge {
    pub version: Digest,
    pub statement: String,
    pub revisions: BTreeMap<NativeRef, i64>,
}

pub(crate) struct Review<'a> {
    snapshot: &'a Snapshot,
    engine: &'a Digest,
    rules: Digest,
    pending: BTreeMap<Digest, Resolution>,
}

impl<'a> Review<'a> {
    pub fn new(snapshot: &'a Snapshot, engine: &'a Engine, options: &Options) -> Self {
        Self {
            snapshot,
            engine: &engine.fingerprint,
            rules: options.rules.digest(),
            pending: options.resolutions.clone(),
        }
    }

    pub fn challenge(
        &mut self,
        id: &Digest,
        revisions: BTreeMap<NativeRef, i64>,
    ) -> Result<(Action, Challenge)> {
        let record = &self.snapshot.get(id).expect("generated assertion").record;
        let removal = Patch {
            edits: vec![Edit::Remove {
                id: id.clone(),
                expected: record.revision().clone(),
            }],
        };
        let scope = review_scope(self.snapshot, &removal)?;
        let basis = scope
            .as_ref()
            .map_or_else(|| self.snapshot.commit().to_string(), Digest::to_string);
        let version = domain_digest(
            "trakkin:generated-challenge:v1",
            &serde_json::to_vec(&(
                &self.snapshot.manifest().instance,
                self.engine,
                &self.rules,
                id,
                record.revision(),
                basis,
                &revisions,
            ))?,
        );
        let action = match self.pending.remove(&version) {
            None => Action::Challenge,
            Some(Resolution::Adopt) => Action::Adopt,
            Some(Resolution::Retire) => Action::Retire,
        };
        Ok((
            action,
            Challenge {
                version,
                statement: record.format(),
                revisions,
            },
        ))
    }

    pub fn finish(self) -> Result<()> {
        if let Some(version) = self.pending.keys().next() {
            anyhow::bail!(
                "Challenge {version} changed or is no longer open. Review the current discovery report."
            );
        }
        Ok(())
    }
}
