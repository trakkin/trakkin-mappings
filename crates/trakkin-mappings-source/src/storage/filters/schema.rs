use std::collections::BTreeMap;

use serde::{Serialize, Serializer};
use sift_query::{FieldRef, Operator, SearchEntity, ValueType};

use super::{LIMITS, Limits};

#[derive(Clone, Copy, Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub(super) enum Arity {
    None,
    One,
    Pair,
    List,
}

#[derive(Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
struct Description {
    label: &'static str,
    arity: Arity,
    suggest: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<&'static str>,
}

#[derive(Clone, Copy, Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Text,
    Integer,
    Number,
}

pub(super) enum Target {
    Column,
    Tags,
    Metadata { key: String },
}

#[derive(Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Field {
    pub name: String,
    pub label: String,
    pub group: String,
    pub(super) kind: Kind,
    #[serde(serialize_with = "operator_names")]
    #[cfg_attr(feature = "schema", schema(value_type = Vec<String>))]
    pub(super) operators: Vec<Operator>,
    options: Vec<(String, String)>,
    restricted: bool,
    #[serde(skip)]
    pub(super) target: Target,
}

#[derive(Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema), schema(as = SearchHints))]
pub struct Schema {
    fields: Vec<Field>,
    operators: BTreeMap<&'static str, Description>,
    limits: Limits,
}

impl From<Operator> for Arity {
    fn from(op: Operator) -> Self {
        match op {
            Operator::IsNull | Operator::NotNull => Self::None,
            Operator::Between => Self::Pair,
            Operator::InList | Operator::NotIn => Self::List,
            _ => Self::One,
        }
    }
}

impl From<Operator> for Description {
    fn from(op: Operator) -> Self {
        use Operator::*;
        let label = match op {
            Eq => "is",
            Ne => "is not",
            InList => "is one of",
            NotIn => "is not one of",
            IsNull => "is missing",
            NotNull => "is present",
            Contain => "contains",
            OrLike => "matches",
            Ge => "at least",
            Le => "at most",
            Between => "between",
            _ => unreachable!("missing filter label for {op:?}"),
        };
        let hint = match op {
            InList | NotIn => Some(r"Separate values with commas. Use \, for a literal comma."),
            OrLike => Some(
                r"Use abc* for a prefix or *abc for a suffix. * matches any text, ? matches one character. Use \* or \? for literal symbols.",
            ),
            _ => None,
        };
        Self {
            label,
            arity: op.into(),
            suggest: matches!(op, Eq | Ne),
            hint,
        }
    }
}

impl Field {
    pub fn column<E: SearchEntity, T, K>(
        column: FieldRef<E, T, K>,
        group: &str,
        label: &str,
    ) -> Self {
        let meta = E::META.field(column.id()).expect("declared search field");
        assert!(meta.filterable);
        let mut operators = Vec::new();
        let (target, kind) = match meta.value_type {
            ValueType::ArrayText => {
                for name in E::custom_operator_names(meta.id) {
                    let op = name
                        .strip_prefix("tag_")
                        .and_then(Operator::parse)
                        .expect("known tag operator");
                    operators.push(op);
                }
                (Target::Tags, Kind::Text)
            }
            ValueType::I64 => (Target::Column, Kind::Integer),
            ValueType::Text | ValueType::Bool => (Target::Column, Kind::Text),
            other => unreachable!("unsupported search field type: {other:?}"),
        };
        if meta.operators.0 != [Operator::NotNull] {
            operators.extend_from_slice(meta.operators.0);
        }
        Self {
            name: meta.public_name.into(),
            label: label.into(),
            group: group.into(),
            kind,
            operators,
            target,
            options: Vec::new(),
            restricted: false,
        }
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

    pub(crate) fn metadata(source: String, key: String, number: bool) -> Self {
        use Operator::*;
        let mut label = key.replace('_', " ");
        if let Some(initial) = label.get_mut(..1) {
            initial.make_ascii_uppercase();
        }
        let (kind, operators) = if number {
            (
                Kind::Number,
                vec![Eq, Ne, Ge, Le, Between, InList, NotIn, NotNull, IsNull],
            )
        } else {
            (
                Kind::Text,
                vec![Eq, Ne, Contain, OrLike, InList, NotIn, NotNull, IsNull],
            )
        };
        Self {
            name: format!("{source}.{key}"),
            label,
            group: source,
            kind,
            operators,
            options: Vec::new(),
            restricted: false,
            target: Target::Metadata { key },
        }
    }

    pub(super) fn accepts(&self, value: &str) -> bool {
        if value.trim().is_empty() || value.contains('\0') {
            return false;
        }
        match self.kind {
            Kind::Integer => value.parse::<i64>().is_ok(),
            Kind::Number => {
                !value.contains(['e', 'E']) && value.parse::<serde_json::Number>().is_ok()
            }
            Kind::Text => !self.restricted || self.options.iter().any(|(key, _)| key == value),
        }
    }
}

fn operator_names<S: Serializer>(operators: &[Operator], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(operators.iter().map(|op| op.short_name()))
}

impl Default for Schema {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl Schema {
    pub fn new(fields: Vec<Field>) -> Self {
        let mut operators = BTreeMap::new();
        for &op in fields.iter().flat_map(|field| &field.operators) {
            operators
                .entry(op.short_name())
                .or_insert_with(|| op.into());
        }
        Self {
            fields,
            operators,
            limits: LIMITS,
        }
    }
}
