mod field;
mod operator;
mod predicate;

pub use field::{Field, Kind, Schema};
pub use operator::Operator;

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use sqlx::{Postgres, QueryBuilder};

use field::Target;
use predicate::Predicate;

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

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Match {
    #[default]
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
    op: Operator,
    values: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Filters {
    scope: Vec<Predicate>,
    mode: Match,
    predicates: Vec<Predicate>,
}

/// A table of the `sources` that each `reference` is mapped to. A reference can have several rows.
#[derive(Clone, Copy, Debug)]
pub struct Links(pub(super) &'static str);

pub fn fields(sources: &[String], types: &[String]) -> Vec<Field> {
    use Operator as O;
    let catalog = |name, label, kind, operators, target| {
        Field::new(name, "Catalog", label, kind, operators, target)
    };
    let identifier = |name, label, column| {
        let target = Target::Entry(column);
        Field::new(name, "Identifiers", label, Kind::Text, O::TEXT, target)
    };
    let source = Target::Entry("entry.source");
    vec![
        catalog("title", "Title", Kind::Text, O::TEXT, Target::Title),
        catalog(
            "type",
            "Type",
            Kind::Text,
            O::CHOICE,
            Target::Entry("entry.type"),
        )
        .suggestions(types),
        catalog("year", "Year", Kind::Integer, O::NUMBER, Target::Year),
        catalog("source", "Source", Kind::Text, O::CHOICE, source).suggestions(sources),
        catalog("mapped", "Mapped to", Kind::Text, O::LINK, Target::Links).suggestions(sources),
        identifier("id", "Native ID", "entry.native_id"),
        identifier("reference", "Reference", "entry.reference"),
    ]
}

pub fn search_term(text: &str) -> Result<&str, &'static str> {
    if text.len() > 2048 || text.contains('\0') {
        return Err("Search is too long or contains an invalid character.");
    }
    Ok(text.trim())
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
        let mut predicates = Vec::with_capacity(count);
        for chip in selection.filters {
            let field = fields
                .iter()
                .find(|field| field.name == chip.field)
                .ok_or("Unknown filter field.")?;
            if !seen.insert(&field.name) {
                return Err(format!("Duplicate filter: {}.", field.label));
            }
            if !field.operators.contains(&chip.op) {
                return Err("Unsupported filter operator.".into());
            }
            if !chip.op.accepts(chip.values.len())
                || chip.values.iter().any(|value| !field.accepts(value))
            {
                return Err(format!("Invalid values for {}.", field.label));
            }
            predicates.push(Predicate {
                target: field.target.clone(),
                kind: field.kind,
                operator: chip.op,
                values: chip.values,
            });
        }
        Ok(Self {
            scope: Vec::new(),
            mode: selection.mode,
            predicates,
        })
    }

    pub fn from_source(mut self, source: String) -> Self {
        self.scope.push(Predicate {
            target: Target::Entry("entry.source"),
            kind: Kind::Text,
            operator: Operator::Is,
            values: vec![source],
        });
        self
    }

    pub fn unmapped(mut self, source: Option<String>) -> Self {
        self.scope.push(Predicate {
            target: Target::Links,
            kind: Kind::Text,
            operator: if source.is_some() {
                Operator::IsNot
            } else {
                Operator::Missing
            },
            values: source.into_iter().collect(),
        });
        self
    }

    pub fn is_empty(&self) -> bool {
        self.scope.is_empty() && self.predicates.is_empty()
    }

    pub(super) fn push(&self, sql: &mut QueryBuilder<Postgres>, links: Links) {
        self.push_all(sql, |sql, predicate| predicate.push(sql, links));
    }

    pub(super) fn push_pair(
        &self,
        sql: &mut QueryBuilder<Postgres>,
        links: Links,
        sides: [&str; 2],
    ) {
        self.push_all(sql, |sql, predicate| predicate.push_pair(sql, links, sides));
    }

    /// PostgreSQL can't combine the indexes of filters joined by OR, so each one searches on its own.
    pub(super) fn push_indexed(&self, sql: &mut QueryBuilder<Postgres>, links: Links) {
        if self.mode == Match::All || self.predicates.is_empty() {
            return self.push(sql, links);
        }
        for predicate in &self.scope {
            sql.push(" AND ");
            predicate.push(sql, links);
        }
        sql.push(" AND entry.projection_id IN (");
        for (index, predicate) in self.predicates.iter().enumerate() {
            if index > 0 {
                sql.push(" UNION ALL ");
            }
            sql.push(
                "SELECT entry.projection_id FROM ingestion.native_projection entry
                 WHERE entry.state = 'present' AND ",
            );
            predicate.push(sql, links);
        }
        sql.push(")");
    }

    fn push_all(
        &self,
        sql: &mut QueryBuilder<Postgres>,
        push: impl Fn(&mut QueryBuilder<Postgres>, &Predicate),
    ) {
        for predicate in &self.scope {
            sql.push(" AND ");
            push(sql, predicate);
        }
        let separator = match self.mode {
            Match::All => " AND ",
            Match::Any => " OR ",
        };
        for (index, predicate) in self.predicates.iter().enumerate() {
            sql.push(if index == 0 { " AND (" } else { separator });
            push(sql, predicate);
        }
        if !self.predicates.is_empty() {
            sql.push(")");
        }
    }
}

impl Links {
    pub const fn new(table: &'static str) -> Self {
        Self(table)
    }
}

impl Default for Links {
    fn default() -> Self {
        Self("(SELECT NULL AS reference, NULL::text[] AS sources WHERE FALSE)")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn filters_only_accept_the_advertised_fields_types_and_arity() {
        let mut fields = fields(&["co.example".into()], &[]);
        fields.push(Field::metadata("co.example".into(), 1, "year", true));
        for (field, op, values) in [
            ("size", "eq", vec!["100"]),
            ("title", "like", vec!["a"]),
            ("title", "ol", vec!["a", "b"]),
            ("title", "il", vec![]),
            ("title", "il", vec!["a"; 101]),
            ("title", "ct", vec!["a\0"]),
            ("year", "eq", vec!["20.5"]),
            ("year", "ct", vec!["20"]),
            ("mapped", "ct", vec!["example"]),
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
