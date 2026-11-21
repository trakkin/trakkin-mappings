use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use trakkin_mappings_language::{
    EvaluationBudget, Identifier, Meaning, NativeRef, evaluate, parse_record,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Judgement {
    Correct,
    Incorrect,
    Uncertain,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    rule: Identifier,
    mapping: String,
    verdict: Judgement,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct File {
    #[serde(default)]
    audit: Vec<Entry>,
}

#[derive(Debug)]
pub struct Audited {
    pub rule: Identifier,
    pub mapping: String,
    pub verdict: Judgement,
    pub reason: Option<String>,
    pub pair: [NativeRef; 2],
    pub meaning: Meaning,
}

impl File {
    pub(crate) fn resolve(self) -> Result<Vec<Audited>> {
        self.audit
            .into_iter()
            .map(|entry| {
                let invalid = || format!("audited mapping {:?} is invalid", entry.mapping);
                let record = parse_record(&entry.mapping, Default::default())
                    .map_err(|error| anyhow::anyhow!("{}", error.message))
                    .with_context(invalid)?;
                let meaning = evaluate(&record, &mut EvaluationBudget::default())
                    .map_err(|error| anyhow::anyhow!("{}", error.message))
                    .with_context(invalid)?;
                let statement = record.statement();
                let root = |side: &trakkin_mappings_language::Expression| {
                    side.selections
                        .first()
                        .map(|selection| selection.root.clone())
                        .with_context(invalid)
                };
                let (left, right) = (root(&statement.left)?, root(&statement.right)?);
                Ok(Audited {
                    meaning,
                    pair: ordered(left, right),
                    rule: entry.rule,
                    mapping: entry.mapping,
                    verdict: entry.verdict,
                    reason: entry.reason,
                })
            })
            .collect()
    }
}

fn ordered(a: NativeRef, b: NativeRef) -> [NativeRef; 2] {
    if a <= b { [a, b] } else { [b, a] }
}
