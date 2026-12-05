mod endpoints;
mod metadata;
mod schema;
mod sql;

pub use endpoints::{EndpointPage, SearchPath, SearchScope};
pub use schema::{Field, Schema};
pub use sql::PageQuery;

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use sift_query::Operator;
use sqlx::{Postgres, QueryBuilder};

use metadata::{Attribute, Predicate};
use schema::{Arity, Target};

const LIMITS: Limits = Limits {
    bytes: 4096,
    fields: 32,
    values: 100,
};

#[derive(Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
struct Limits {
    bytes: usize,
    fields: usize,
    values: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Match {
    All,
    Any,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    #[serde(rename = "match")]
    mode: Match,
    filters: Vec<Chip>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Chip {
    field: String,
    op: String,
    values: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Filters {
    entries: Vec<(String, String)>,
    attributes: Vec<Attribute>,
    required_sources: BTreeSet<String>,
    any: bool,
}

pub fn search_term(text: &str) -> Result<&str, &'static str> {
    if text.len() > 2048 || text.contains('\0') {
        return Err("Search is too long or contains an invalid character.");
    }
    Ok(text.trim())
}

pub fn push_text_match(sql: &mut QueryBuilder<Postgres>, column: &'static str, term: &str) {
    sql.push(column)
        .push(
            r#" @@ (
                SELECT string_agg(
                    '''' || replace(replace(lexeme, '\', '\\'), '''', '''''') || ''':*', ' & '
                )::tsquery
                FROM unnest(to_tsvector('simple', "#,
        )
        .push_bind(term)
        .push(")))");
}

impl Filters {
    pub fn parse(raw: &str, fields: &[Field]) -> Result<Self, String> {
        if raw.is_empty() {
            return Ok(Self::default());
        }
        if raw.len() > LIMITS.bytes {
            return Err("Shorten your filters or remove some values.".into());
        }
        let selection: Selection = serde_json::from_str(raw).map_err(|_| "Invalid filters.")?;
        let count = selection.filters.len();
        if !(1..=LIMITS.fields).contains(&count) {
            return Err(format!("Choose between 1 and {} filters.", LIMITS.fields));
        }
        let value_count: usize = selection.filters.iter().map(|chip| chip.values.len()).sum();
        if value_count > LIMITS.values {
            return Err(format!("Choose up to {} filter values.", LIMITS.values));
        }
        let mut seen = BTreeSet::new();
        let mut filters = Self {
            any: count > 1 && matches!(selection.mode, Match::Any),
            ..Self::default()
        };
        for (index, chip) in selection.filters.into_iter().enumerate() {
            let field = fields
                .iter()
                .find(|field| field.name == chip.field)
                .ok_or("Unknown filter field.")?;
            if !seen.insert(&field.name) {
                return Err(format!("Duplicate filter: {}.", field.label));
            }
            filters.push(index, field, chip)?;
        }
        if filters.any {
            if filters.attributes.len() != count {
                filters.attributes.clear();
            }
            let groups = (0..count)
                .map(|index| format!("f{index}"))
                .collect::<Vec<_>>();
            filters.entries.push(("gexpr".into(), groups.join("|")));
        }
        Ok(filters)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn required_sources(&self) -> impl Iterator<Item = &str> {
        self.required_sources.iter().map(String::as_str)
    }

    fn push(&mut self, index: usize, field: &Field, chip: Chip) -> Result<(), String> {
        let op = Operator::parse(&chip.op)
            .filter(|op| field.operators.contains(op))
            .ok_or("Unsupported filter operator.")?;
        let mut values = chip.values;
        let arity = Arity::from(op);
        let valid = match arity {
            Arity::None => values.is_empty(),
            Arity::One => values.len() == 1,
            Arity::Pair => values.len() == 2,
            Arity::List => !values.is_empty(),
        };
        if !valid || values.iter().any(|value| !field.accepts(value)) {
            return Err(format!("Invalid values for {}.", field.label));
        }
        if op == Operator::OrLike {
            values[0] = wildcard_pattern(&values[0]);
        }
        let (column, operation) = match &field.target {
            Target::Metadata { key } => {
                if op == Operator::Contain {
                    values[0] = contains_pattern(&values[0]);
                }
                if !self.any {
                    self.required_sources.insert(field.group.clone());
                }
                values.splice(..0, [field.group.clone(), key.clone()]);
                let predicate = Predicate::lookup(field.kind, op)?;
                let packed = pack(&values);
                self.attributes.extend(predicate.attribute(values));
                values = packed;
                ("attribute", predicate.name.into())
            }
            Target::Tags if !matches!(arity, Arity::None) => {
                if matches!(arity, Arity::List) {
                    values = pack(&values);
                }
                (field.name.as_str(), format!("tag_{}", op.short_name()))
            }
            _ => (field.name.as_str(), op.short_name().into()),
        };
        let key = format!("f{index}.{column}");
        self.entries.push((format!("{key}-op"), operation));
        self.entries
            .extend(values.into_iter().map(|value| (key.clone(), value)));
        Ok(())
    }
}

fn pack(values: &[String]) -> Vec<String> {
    vec![serde_json::to_string(values).expect("strings serialize")]
}

fn push_literal(pattern: &mut String, ch: char) {
    if matches!(ch, '%' | '_' | '\\') {
        pattern.push('\\');
    }
    pattern.push(ch);
}

fn contains_pattern(input: &str) -> String {
    let mut pattern = String::from("%");
    for ch in input.chars() {
        push_literal(&mut pattern, ch);
    }
    pattern.push('%');
    pattern
}

fn wildcard_pattern(input: &str) -> String {
    let mut pattern = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '*' => pattern.push('%'),
            '?' => pattern.push('_'),
            '\\' => {
                let escaped = chars.next_if(|next| matches!(next, '*' | '?' | '\\'));
                push_literal(&mut pattern, escaped.unwrap_or('\\'));
            }
            _ => push_literal(&mut pattern, ch),
        }
    }
    pattern
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn contains_is_literal_and_only_matches_interprets_wildcards() {
        assert_eq!(wildcard_pattern(r"id_*\?100%?\*"), r"id\_%?100\%_*");
        assert_eq!(wildcard_pattern("a\\b\\"), r"a\\b\\");
        assert_eq!(wildcard_pattern(r"a\\*?"), r"a\\%_");
        assert_eq!(contains_pattern(r"id_*\?100%"), r"%id\_*\\?100\%%");
    }

    #[test]
    fn filters_only_accept_the_advertised_fields_types_and_arity() {
        let mut fields = crate::storage::native_search::fields(&[], &[]);
        fields.push(Field::metadata("co.example".into(), "year".into(), true));
        for (field, op, values) in [
            ("size", "eq", vec!["100"]),
            ("title", "ol", vec!["a", "b"]),
            ("title", "il", vec![]),
            ("title", "il", vec!["a"; 101]),
            ("title", "ct", vec!["a\0"]),
            ("medium", "eq", vec!["unknown"]),
            ("co.example.year", "ct", vec!["2000"]),
            ("co.example.year", "bt", vec!["10", "bad"]),
            ("co.example.year", "il", vec!["1e300000"]),
            ("co.example.year", "nn", vec!["5"]),
        ] {
            let input = json!({"match":"all", "filters":[{"field":field,"op":op,"values":values}]})
                .to_string();
            assert!(Filters::parse(&input, &fields).is_err(), "{input}");
        }
        let filter = json!({"field":"title", "op":"eq", "values":["a"]});
        let duplicate = json!({"match":"any","filters":[filter, filter]}).to_string();
        assert!(Filters::parse(&duplicate, &fields).is_err());
    }
}
