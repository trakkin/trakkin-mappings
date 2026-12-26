use std::collections::{BTreeSet, HashMap, HashSet};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use trakkin_mappings_language::{
    Alignment, Fragment, Meaning, NativeRef, Polarity, evaluate, parse_record,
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

#[derive(Default)]
pub struct Audit(Vec<Case>);

struct Case {
    mapping: String,
    verdict: Verdict,
    meaning: Meaning,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Share {
    None,
    Partial,
    All,
}

#[derive(Debug, Default, Serialize)]
pub struct Score {
    pub correct: usize,
    pub lost: Vec<String>,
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

    pub(crate) fn score(&self, mappings: impl Iterator<Item = Meaning>) -> Score {
        let mut exact = HashSet::new();
        let mut found = HashMap::<_, Vec<Fragment>>::new();
        let domains = |fragment: &Fragment| {
            (
                fragment.origin.domain.clone(),
                fragment.target.domain.clone(),
            )
        };
        for mapping in mappings {
            match mapping.alignment {
                Alignment::Positional(parts) if mapping.operator.polarity == Polarity::Assert => {
                    for part in parts {
                        for fragment in [part.reversed(), part] {
                            found.entry(domains(&fragment)).or_default().push(fragment);
                        }
                    }
                }
                _ => {
                    exact.insert(mapping.fingerprint());
                }
            }
        }
        for fragments in found.values_mut() {
            fragments.sort_unstable_by(|a, b| a.origin.lower.cmp(&b.origin.lower));
        }
        let mut score = Score::default();
        for case in &self.0 {
            if case.verdict == Verdict::Uncertain {
                continue;
            }
            let matched = match &case.meaning.alignment {
                Alignment::Positional(parts)
                    if case.meaning.operator.polarity == Polarity::Assert =>
                {
                    let mut shares = parts.iter().map(|part| {
                        share(part, found.get(&domains(part)).map_or(&[], Vec::as_slice))
                    });
                    if case.verdict == Verdict::Correct {
                        shares.all(|share| share == Share::All)
                    } else {
                        shares.any(|share| share != Share::None)
                    }
                }
                _ => exact.contains(&case.meaning.fingerprint()),
            };
            match (case.verdict, matched) {
                (Verdict::Correct, true) => score.correct += 1,
                (Verdict::Correct, false) => score.lost.push(case.mapping.clone()),
                (Verdict::Incorrect, true) => score.incorrect.push(case.mapping.clone()),
                _ => {}
            }
        }
        score
    }
}

fn share(fragment: &Fragment, others: &[Fragment]) -> Share {
    // The same position can appear in several mappings. Only extend the covered prefix.
    let start = &fragment.origin.lower;
    let end = fragment.origin.upper.as_ref();
    let mut through = start;
    for other in others {
        let from = start.max(&other.origin.lower);
        let until = other.origin.upper.as_ref();
        if end.is_some_and(|end| from >= end) {
            break;
        }
        if until.is_some_and(|until| until <= through)
            || other.slope != fragment.slope
            || fragment.map(from) != other.map(from)
        {
            continue;
        }
        if from > through {
            return Share::Partial;
        }
        // An open range may have acquired an end since it was judged.
        let Some(end) = end else {
            return Share::All;
        };
        match until {
            Some(until) if until < end => through = until,
            _ => return Share::All,
        }
    }
    if through == start {
        Share::None
    } else {
        Share::Partial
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
reason = "Overlapping ranges still miss the last two parts"

[[audit]]
mapping = "a://3 :: part(part=1..) <=> b://3 :: part(part=2..)"
verdict = "incorrect"
"#;
    let found = [
        "b://1 :: part(part=1..4) <=> a://1 :: part(part=1..4)",
        "a://1 :: part(part=5..12) <=> b://1 :: part(part=5..12)",
        "a://2 :: part(part=1..5) <=> b://2 :: part(part=1..5)",
        "a://2 :: part(part=3..8) <=> b://2 :: part(part=3..8)",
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

#[test]
fn an_open_range_still_needs_its_first_position() {
    let audit = Audit::parse(
        r#"
[[audit]]
mapping = "a://1 :: part(part=1..) <=> b://1 :: part(part=1..)"
verdict = "correct"
"#,
    )
    .unwrap();
    let score = |text| audit.score(std::iter::once(meaning(text).unwrap())).correct;
    assert_eq!(
        score("a://1 :: part(part=1..12) <=> b://1 :: part(part=1..12)"),
        1
    );
    assert_eq!(
        score("a://1 :: part(part=8..12) <=> b://1 :: part(part=8..12)"),
        0
    );
}

#[test]
fn a_group_needs_a_matching_mapping_and_an_exclusion_is_not_a_match() {
    let audit = Audit::parse(
        r#"
[[audit]]
mapping = "a://1 <=> {b://1, b://2}"
verdict = "correct"

[[audit]]
mapping = "a://3 <=> b://3"
verdict = "correct"
"#,
    )
    .unwrap();
    let exclusion = meaning("# Different works\na://3 !<=> b://3").unwrap();
    let group = meaning("{b://2, b://1} <=> a://1").unwrap();
    assert_eq!(audit.score([exclusion].into_iter()).correct, 0);
    assert_eq!(audit.score([group].into_iter()).correct, 1);
}
