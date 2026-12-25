use std::collections::{BTreeSet, HashMap};

use anyhow::{Context, Result};
use num_rational::BigRational;
use num_traits::Zero;
use serde::{Deserialize, Serialize};
use trakkin_mappings_language::{
    Alignment, Fragment, Meaning, NativeRef, compare_upper_bounds, evaluate, parse_record,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Correct,
    Incorrect,
    Uncertain,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    mapping: String,
    verdict: Verdict,
    #[serde(default)]
    #[expect(dead_code, reason = "written for people")]
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    audit: Vec<Entry>,
}

/// Mappings that people judged.
#[derive(Default)]
pub struct Audit(Vec<Case>);

struct Case {
    mapping: String,
    verdict: Verdict,
    meaning: Meaning,
}

/// How a set of mappings does against the judged ones.
#[derive(Debug, Default, Serialize)]
pub struct Score {
    /// How many of the correct ones it has in full.
    pub correct: usize,
    /// The correct ones it doesn't have, or only in part.
    pub lost: Vec<String>,
    /// The incorrect ones it has at least a part of.
    pub incorrect: Vec<String>,
}

impl Audit {
    pub fn parse(text: &str) -> Result<Self> {
        let file: File = toml::from_str(text)?;
        let cases = file.audit.into_iter().map(|entry| {
            let meaning = meaning(&entry.mapping)
                .with_context(|| format!("Judged mapping {:?} is invalid", entry.mapping))?;
            Ok(Case {
                mapping: entry.mapping,
                verdict: entry.verdict,
                meaning,
            })
        });
        Ok(Self(cases.collect::<Result<_>>()?))
    }

    pub(crate) fn roots(&self) -> BTreeSet<&NativeRef> {
        let sides = self
            .0
            .iter()
            .flat_map(|case| case.meaning.left.iter().chain(&case.meaning.right));
        sides.map(|interval| interval.domain.root()).collect()
    }

    /// Compares the judged mappings with others that have one of their entries.
    pub(crate) fn score(&self, mappings: impl Iterator<Item = Meaning>) -> Score {
        let mut found = HashMap::<_, Vec<Fragment>>::new();
        for fragment in mappings.flat_map(|meaning| fragments(&meaning)) {
            for fragment in [fragment.reversed(), fragment] {
                let domains = (
                    fragment.origin.domain.clone(),
                    fragment.target.domain.clone(),
                );
                found.entry(domains).or_default().push(fragment);
            }
        }
        let mut score = Score::default();
        for case in &self.0 {
            let shares = fragments(&case.meaning).into_iter().map(|fragment| {
                let domains = (
                    fragment.origin.domain.clone(),
                    fragment.target.domain.clone(),
                );
                share(&fragment, found.get(&domains).map_or(&[], Vec::as_slice))
            });
            let shares = shares.collect::<Vec<_>>();
            match case.verdict {
                Verdict::Uncertain => {}
                Verdict::Incorrect if shares.iter().any(|share| *share > Share::None) => {
                    score.incorrect.push(case.mapping.clone());
                }
                Verdict::Incorrect => {}
                Verdict::Correct if shares.iter().all(|share| *share == Share::All) => {
                    score.correct += 1;
                }
                Verdict::Correct => score.lost.push(case.mapping.clone()),
            }
        }
        score
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Share {
    None,
    Some,
    All,
}

/// How much of a fragment is also in others between the same two domains.
fn share(fragment: &Fragment, others: &[Fragment]) -> Share {
    let mut same = BigRational::zero();
    let mut shares = Share::None;
    for other in others {
        let start = (&fragment.origin.lower).max(&other.origin.lower);
        let (one, two) = (fragment.origin.upper.as_ref(), other.origin.upper.as_ref());
        let end = if compare_upper_bounds(one, two).is_le() {
            one
        } else {
            two
        };
        if fragment.map(start) != other.map(start) || end.is_some_and(|end| end <= start) {
            continue;
        }
        shares = Share::Some;
        match end {
            Some(end) => same += end - start,
            None => return Share::All,
        }
    }
    match fragment.origin.width() {
        Some(width) if same < width => shares,
        // A mapping without an end can have got one since it was judged.
        _ if shares == Share::Some => Share::All,
        _ => shares,
    }
}

fn fragments(meaning: &Meaning) -> Vec<Fragment> {
    match &meaning.alignment {
        Alignment::Positional(fragments) => fragments.clone(),
        Alignment::Collective => Vec::new(),
    }
}

pub(crate) fn meaning(text: &str) -> Result<Meaning> {
    let invalid = |error: trakkin_mappings_language::Diagnostic| anyhow::anyhow!(error.message);
    let record = parse_record(text, Default::default()).map_err(invalid)?;
    evaluate(&record, &mut Default::default()).map_err(invalid)
}

#[test]
fn judged_mappings_count_by_the_units_they_cover() {
    let audit = r#"
[[audit]]
mapping = "a://1 :: part(part=1..10) <=> b://1 :: part(part=1..10)"
verdict = "correct"

[[audit]]
mapping = "a://2 :: part(part=1..10) <=> b://2 :: part(part=1..10)"
verdict = "correct"
reason = "Only the first half is found"

[[audit]]
mapping = "a://3 :: part(part=1..) <=> b://3 :: part(part=2..)"
verdict = "incorrect"
"#;
    let found = [
        "b://1 :: part(part=1..4) <=> a://1 :: part(part=1..4)",
        "a://1 :: part(part=5..12) <=> b://1 :: part(part=5..12)",
        "a://2 :: part(part=1..5) <=> b://2 :: part(part=1..5)",
        "a://3 :: part(part=1..9) <=> b://3 :: part(part=1..9)",
    ];
    let audit = Audit::parse(audit).unwrap();
    let score = |found: &[&str]| audit.score(found.iter().map(|text| meaning(text).unwrap()));
    let first = score(&found);
    assert_eq!((first.correct, first.lost.len()), (1, 1));
    assert!(first.incorrect.is_empty());
    let wrong = score(&["a://3 :: part(part=1..9) <=> b://3 :: part(part=2..10)"]);
    assert_eq!((wrong.correct, wrong.lost.len()), (0, 2));
    assert_eq!(wrong.incorrect.len(), 1);
}
