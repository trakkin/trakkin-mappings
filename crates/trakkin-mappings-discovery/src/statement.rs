use trakkin_mappings_corpus::DISCOVERED;
use trakkin_mappings_language::{
    Annotation, Argument, Identifier, NativeRef, Polarity, Record, Relation,
};
use trakkin_mappings_source::projection::{Unit, capitalized};

pub(crate) fn discovered(
    rule: &Identifier,
    fields: &[Argument],
    left: &str,
    operator: &str,
    right: &str,
) -> String {
    let annotation = Annotation {
        name: DISCOVERED.parse().expect("valid annotation name"),
        arguments: std::iter::once(Argument::Identifier(rule.clone()))
            .chain(fields.iter().cloned())
            .collect(),
    };
    format!("{annotation}\n{left} {operator} {right}\n")
}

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
            "structure" | "match" => {}
            "identifier" => evidence.extend(words.next().map(|field| format!("Same ID: {field}"))),
            _ => evidence.push(capitalized(word)),
        }
    }
    evidence
}

pub(crate) fn quote(value: &str) -> String {
    serde_json::to_string(value).expect("JSON string")
}

pub(crate) fn axis(root: &NativeRef, target: &Identifier, end: Option<u64>) -> String {
    let end = end.map_or_else(String::new, |end| end.to_string());
    format!("{} :: {target}({target}=1..{end})", quote(root.as_str()))
}

pub(crate) fn window(
    root: &NativeRef,
    target: &Identifier,
    mut units: &[&Unit],
    open: bool,
) -> Option<String> {
    let root = quote(root.as_str());
    let mut segments = Vec::new();
    while let Some((first, tail)) = units.split_first() {
        let start: i64 = first.at.get(target)?.parse().ok()?;
        let same_segment = |unit: &Unit| {
            unit.at.len() == first.at.len()
                && first
                    .at
                    .iter()
                    .all(|(name, value)| name == target || unit.at.get(name) == Some(value))
        };
        let mut last = start;
        let mut count = 1;
        for unit in tail.iter().take_while(|unit| same_segment(unit)) {
            let position = unit.at.get(target)?.parse::<i64>().ok()?;
            if last.checked_add(1) != Some(position) {
                break;
            }
            last = position;
            count += 1;
        }
        units = &units[count..];
        let ordinal = if open && units.is_empty() {
            format!("{start}..")
        } else if start == last {
            start.to_string()
        } else {
            format!("{start}..{last}")
        };
        let fields = first
            .at
            .iter()
            .map(|(name, value)| {
                let value = if name == target {
                    ordinal.clone()
                } else {
                    quote(value)
                };
                format!("{name}={value}")
            })
            .collect::<Vec<_>>()
            .join(", ");
        segments.push(format!("{root} :: {target}({fields})"));
    }
    match segments.as_slice() {
        [] => None,
        [_] => segments.pop(),
        _ => Some(format!("[{}]", segments.join(", "))),
    }
}

pub(crate) fn owned(record: &Record) -> bool {
    record.statement().operator.relation == Relation::Eq
        && record.statement().operator.polarity == Polarity::Assert
        && record.metadata().annotation(DISCOVERED).is_some()
}

#[test]
fn evidence_reads_as_words() {
    for (annotation, expected) in [
        ("match title first_release", vec!["Title", "First release"]),
        (
            r#"structure identifier "com.imdb" numbering"#,
            vec!["Same ID: com.imdb", "Numbering"],
        ),
    ] {
        let text = format!("#[discovered {annotation}]\na://1 <=> b://1\n");
        let record = trakkin_mappings_language::parse_record(&text, Default::default()).unwrap();
        assert_eq!(evidence(&record), expected);
    }
}
