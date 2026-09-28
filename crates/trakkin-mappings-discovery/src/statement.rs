use trakkin_mappings_corpus::DISCOVERED;
use trakkin_mappings_language::{Annotation, Argument, Identifier, NativeRef};

pub(crate) fn discovered(
    rule: &Identifier,
    fields: &[Argument],
    left: &str,
    right: &str,
) -> String {
    let annotation = Annotation {
        name: DISCOVERED.parse().expect("valid annotation name"),
        arguments: std::iter::once(Argument::Identifier(rule.clone()))
            .chain(fields.iter().cloned())
            .collect(),
    };
    format!("{annotation}\n{left} <=> {right}\n")
}

pub(crate) fn quote(value: &str) -> String {
    serde_json::to_string(value).expect("JSON string")
}

pub(crate) fn axis(root: &NativeRef, target: &Identifier, end: Option<u64>) -> String {
    let end = end.map_or_else(String::new, |end| end.to_string());
    format!("{} :: {target}({target}=1..{end})", quote(root.as_str()))
}
