use std::collections::BTreeMap;

use trakkin_mappings_corpus::DISCOVERED;
use trakkin_mappings_language::{
    Annotation, Argument, Coordinates, Identifier, NativeRef, Polarity, Record, Relation,
};
use trakkin_mappings_source::projection::capitalized;

const IDENTIFIER: &str = "identifier";
const THROUGH: &str = "through";

/// Puts what speaks for a statement in front of it. Two entries that were never compared with each
/// other were found through other services.
pub(crate) fn discovered<'a>(
    evidence: impl Iterator<Item = &'static str>,
    through: impl Iterator<Item = &'a str>,
    statement: &str,
) -> String {
    let word = |word: &str| Argument::Identifier(word.parse().expect("a valid word"));
    let mut arguments = evidence.map(word).collect::<Vec<_>>();
    for namespace in through {
        arguments.extend([word(THROUGH), Argument::Text(namespace.to_owned())]);
    }
    let annotation = Annotation {
        name: DISCOVERED.parse().expect("a valid annotation name"),
        arguments,
    };
    format!("{annotation}\n{statement}\n")
}

/// Writes a segment of an entry or numbers in it.
pub(crate) fn selection(
    root: &NativeRef,
    target: &Identifier,
    at: &Coordinates,
    numbers: Option<String>,
) -> String {
    let at = at.iter().map(|(name, value)| (name, quote(value)));
    let mut at = at.collect::<BTreeMap<_, _>>();
    at.extend(numbers.map(|numbers| (target, numbers)));
    let at = at.iter().map(|(name, value)| format!("{name}={value}"));
    let at = at.collect::<Vec<_>>().join(", ");
    format!("{} :: {target}({at})", quote(root))
}

/// Writes the numbers from the first to the last, or all from the first on.
pub(crate) fn numbers(first: i64, last: Option<i64>) -> String {
    match last {
        Some(last) if last == first => first.to_string(),
        Some(last) => format!("{first}..{last}"),
        None => format!("{first}.."),
    }
}

pub(crate) fn quote(value: impl ToString) -> String {
    serde_json::to_string(&value.to_string()).expect("a string is valid JSON")
}

/// Says in words what speaks for a statement.
pub fn evidence(record: &Record) -> Vec<String> {
    let mut words = record
        .metadata()
        .annotation(DISCOVERED)
        .into_iter()
        .flat_map(|annotation| &annotation.arguments)
        .map(|argument| match argument {
            Argument::Identifier(name) => name.as_str(),
            Argument::Text(text) => text,
        });
    let mut evidence = Vec::new();
    while let Some(word) = words.next() {
        match word {
            IDENTIFIER => evidence.push("Same ID".to_owned()),
            THROUGH => evidence.extend(words.next().map(|name| format!("Through {name}"))),
            _ => evidence.push(capitalized(word)),
        }
    }
    evidence
}

/// Whether discovery wrote a record. All others are contributions.
pub(crate) fn owned(record: &Record) -> bool {
    record.statement().operator.relation == Relation::Eq
        && record.statement().operator.polarity == Polarity::Assert
        && record.metadata().annotation(DISCOVERED).is_some()
}

#[test]
fn evidence_reads_as_words() {
    let text = discovered(
        ["identifier", "dates"].into_iter(),
        ["example.middle"].into_iter(),
        "a://1 <=> b://1",
    );
    let record = trakkin_mappings_language::parse_record(&text, Default::default()).unwrap();
    assert!(owned(&record));
    assert_eq!(
        evidence(&record),
        ["Same ID", "Dates", "Through example.middle"]
    );
}
