use sift_query::Operator;
use sqlx::{Postgres, QueryBuilder};

use super::schema::Kind;

#[derive(Debug)]
pub(super) struct Attribute {
    condition: &'static str,
    operand: Vec<String>,
}

pub(super) struct Predicate {
    pub name: &'static str,
    pub native: &'static str,
    pub endpoints: &'static str,
    condition: Option<&'static str>,
}

macro_rules! matches_field {
    ($arg:literal) => {
        concat!(
            "field_id = (SELECT field_id FROM ingestion.field_names ",
            "WHERE source = ",
            $arg,
            "[1] AND name = ",
            $arg,
            "[2])"
        )
    };
}

impl Attribute {
    pub fn push_match(&self, sql: &mut QueryBuilder<Postgres>) {
        sql.push(" CROSS JOIN (VALUES (")
            .push_bind(&self.operand)
            .push("::text[])) AS input(arg) WHERE ")
            .push(matches_field!("arg"))
            .push(" AND ")
            .push(self.condition);
    }
}

impl Predicate {
    pub fn lookup(kind: Kind, operator: Operator) -> Result<&'static Self, String> {
        let name = match operator {
            Operator::NotNull => "present".into(),
            Operator::IsNull => "missing".into(),
            _ if matches!(kind, Kind::Text) => format!("text_{}", operator.short_name()),
            _ => format!("number_{}", operator.short_name()),
        };
        PREDICATES
            .iter()
            .find(|op| op.name == name)
            .ok_or_else(|| "Unsupported metadata operator.".into())
    }

    pub fn attribute(&self, operand: Vec<String>) -> Option<Attribute> {
        self.condition
            .map(|condition| Attribute { condition, operand })
    }
}

macro_rules! metadata {
    ($name:literal, $condition:literal) => {
        metadata!($name, $condition, concat!(" AND ", $condition), Some($condition))
    };
    ($name:literal, all $condition:literal) => {
        metadata!($name, $condition, concat!(" HAVING bool_and(", $condition, ")"), None)
    };
    ($name:literal, $condition:literal, $endpoint:expr, $index:expr) => {
        Predicate {
            name: $name,
            native: concat!(
                "({field} = ({0})[1] AND EXISTS (SELECT 1 FROM ingestion.field_values ",
                "CROSS JOIN (VALUES ({0})) AS input(arg) ",
                "WHERE projection_id = candidates.projection_id AND ",
                matches_field!("arg"), " AND ",
                $condition, "))"
            ),
            endpoints: concat!(
                "EXISTS (SELECT 1 FROM ingestion.current_field CROSS JOIN (VALUES ({0})) AS input(arg) ",
                "WHERE reference = ANY(candidates.{field}) AND ",
                matches_field!("arg"),
                $endpoint, " OFFSET 0)"
            ),
            condition: $index,
        }
    };
}

pub(super) const PREDICATES: &[Predicate] = &[
    metadata!("text_eq", "lower(content) = lower(arg[3])"),
    metadata!("text_ne", all "lower(content) <> lower(arg[3])"),
    metadata!("text_ct", "lower(content) LIKE lower(arg[3])"),
    metadata!("text_ol", "lower(content) LIKE lower(arg[3])"),
    metadata!(
        "text_il",
        "lower(content) = ANY(ARRAY(SELECT lower(v) FROM unnest(arg[3:]) v))"
    ),
    metadata!("text_ni", all "lower(content) <> ALL(ARRAY(SELECT lower(v) FROM unnest(arg[3:]) v))"),
    metadata!("number_eq", "amount = arg[3]::numeric"),
    metadata!("number_ne", all "amount <> arg[3]::numeric"),
    metadata!("number_ge", "amount >= arg[3]::numeric"),
    metadata!("number_le", "amount <= arg[3]::numeric"),
    metadata!(
        "number_bt",
        "amount BETWEEN arg[3]::numeric AND arg[4]::numeric"
    ),
    metadata!("number_il", "amount = ANY(arg[3:]::numeric[])"),
    metadata!("number_ni", all "amount <> ALL(arg[3:]::numeric[])"),
    metadata!("present", "TRUE"),
    Predicate {
        name: "missing",
        native: concat!(
            "({field} = ({0})[1] AND NOT EXISTS (SELECT 1 FROM ingestion.field_values ",
            "WHERE projection_id = candidates.projection_id AND ",
            matches_field!("({0})"),
            "))"
        ),
        endpoints: concat!(
            "(EXISTS (SELECT 1 FROM ingestion.current_native ",
            "WHERE source = ({0})[1] AND reference = ANY(candidates.{field}) OFFSET 0) ",
            "AND NOT EXISTS (SELECT 1 FROM ingestion.current_field ",
            "WHERE reference = ANY(candidates.{field}) AND ",
            matches_field!("({0})"),
            " OFFSET 0))"
        ),
        condition: None,
    },
];
