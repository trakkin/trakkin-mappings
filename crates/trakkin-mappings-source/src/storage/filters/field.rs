use std::collections::BTreeMap;

use serde::Serialize;

use super::{LIMITS, Limits, Operator, operator::Description};
use crate::projection::capitalized;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    Integer,
    Number,
}

#[derive(Clone, Debug)]
pub(super) enum Target {
    Row(&'static str),
    Entry(&'static str),
    Title,
    Year,
    Links,
    Metadata { source: String, id: i32 },
}

#[derive(Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Field {
    pub name: String,
    pub label: String,
    pub group: String,
    pub(super) kind: Kind,
    pub(super) operators: &'static [Operator],
    options: Vec<(String, String)>,
    restricted: bool,
    #[serde(skip)]
    pub(super) target: Target,
}

#[derive(Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema), schema(as = SearchHints))]
pub struct Schema {
    fields: Vec<Field>,
    operators: BTreeMap<Operator, Description>,
    limits: Limits,
}

impl Field {
    pub fn row(
        name: &str,
        group: &str,
        label: &str,
        kind: Kind,
        operators: &'static [Operator],
        column: &'static str,
    ) -> Self {
        Self::new(name, group, label, kind, operators, Target::Row(column))
    }

    pub(super) fn new(
        name: &str,
        group: &str,
        label: &str,
        kind: Kind,
        operators: &'static [Operator],
        target: Target,
    ) -> Self {
        Self {
            name: name.into(),
            label: label.into(),
            group: group.into(),
            kind,
            operators,
            options: Vec::new(),
            restricted: false,
            target,
        }
    }

    pub(crate) fn metadata(source: String, id: i32, key: &str, number: bool) -> Self {
        let (kind, operators) = if number {
            (Kind::Number, Operator::NUMBER)
        } else {
            (Kind::Text, Operator::TEXT)
        };
        Self::new(
            &format!("{source}.{key}"),
            &source.clone(),
            &capitalized(key),
            kind,
            operators,
            Target::Metadata { source, id },
        )
    }

    pub fn choices(mut self, values: &[(&str, &str)]) -> Self {
        self.options = values
            .iter()
            .map(|&(value, label)| (value.into(), label.into()))
            .collect();
        self.restricted = true;
        self
    }

    pub fn suggestions(mut self, values: &[String]) -> Self {
        self.options = values
            .iter()
            .map(|value| (value.clone(), value.clone()))
            .collect();
        self
    }

    pub(super) fn accepts(&self, value: &str) -> bool {
        if value.trim().is_empty() || value.contains('\0') {
            return false;
        }
        match self.kind {
            Kind::Integer => value.parse::<i32>().is_ok_and(|number| {
                !matches!(self.target, Target::Year) || (1..=9999).contains(&number)
            }),
            Kind::Number => {
                !value.contains(['e', 'E']) && value.parse::<serde_json::Number>().is_ok()
            }
            Kind::Text => !self.restricted || self.options.iter().any(|(key, _)| key == value),
        }
    }
}

impl Default for Schema {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl Schema {
    pub fn new(fields: Vec<Field>) -> Self {
        let operators = fields
            .iter()
            .flat_map(|field| field.operators)
            .map(|&operator| (operator, operator.describe()))
            .collect();
        Self {
            fields,
            operators,
            limits: LIMITS,
        }
    }
}
