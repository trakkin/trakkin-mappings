use trakkin_mappings_corpus::DISCOVERED;
use trakkin_mappings_language::{
    Annotation, Argument, Identifier, NativeRef, Polarity, Record, Relation,
};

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

pub(crate) fn quote(value: &str) -> String {
    serde_json::to_string(value).expect("JSON string")
}

pub(crate) fn axis(root: &NativeRef, target: &Identifier, end: Option<u64>) -> String {
    let end = end.map_or_else(String::new, |end| end.to_string());
    format!("{} :: {target}({target}=1..{end})", quote(root.as_str()))
}

pub(crate) fn owned(record: &Record) -> bool {
    record.statement().operator.relation == Relation::Eq
        && record.statement().operator.polarity == Polarity::Assert
        && record.metadata().annotation(DISCOVERED).is_some()
}
