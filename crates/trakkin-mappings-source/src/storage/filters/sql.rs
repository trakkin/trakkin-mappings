use std::sync::{Arc, LazyLock};

use sift_query::{
    CustomOperator, ParamParser, PgBindValue, PgRenderer, QueryHardLimits, QueryLimits, QueryPlan,
    QueryPolicy, QueryTarget, RawParams, ScalarValue, SearchEntity, ServerScope, ValueType,
};
use sqlx::{Arguments, Postgres, QueryBuilder, postgres::PgArguments};

use super::{Filters, LIMITS};

const TAGS: &[(&str, ValueType, &str)] = &[
    ("tag_eq", ValueType::Text, "{field} @> ARRAY[{0}]"),
    ("tag_ne", ValueType::Text, "NOT ({field} @> ARRAY[{0}])"),
    (
        "tag_ct",
        ValueType::Text,
        "EXISTS (SELECT 1 FROM unnest({field}) tag WHERE strpos(tag, {0}) > 0)",
    ),
    (
        "tag_ol",
        ValueType::Text,
        "EXISTS (SELECT 1 FROM unnest({field}) tag WHERE tag LIKE {0})",
    ),
    ("tag_il", ValueType::ArrayText, "{field} && {0}"),
    ("tag_ni", ValueType::ArrayText, "NOT ({field} && {0})"),
];

static POLICY: LazyLock<QueryPolicy> = LazyLock::new(policy);

#[derive(Clone)]
pub(super) struct Select {
    args: PgArguments,
    sql: Arc<str>,
}

pub struct PageQuery {
    pub scope: QueryBuilder<Postgres>,
    select: Arc<str>,
}

fn policy() -> QueryPolicy {
    let limits = QueryLimits::default()
        .with_max_page_size(101)
        .with_max_raw_items(LIMITS.values + 2 * LIMITS.fields + 3);
    let mut policy =
        QueryPolicy::with_hard_limits(Default::default(), limits.clone(), QueryHardLimits(limits))
            .expect("valid filter limits");
    for &(name, input, sql) in TAGS {
        let op = CustomOperator::typed(name, sql, 1, ValueType::ArrayText, input)
            .expect("valid filter template");
        policy = policy
            .with_custom_operator(op, input)
            .expect("unique operator");
    }
    policy
}

impl Select {
    pub fn page(self) -> PageQuery {
        PageQuery {
            scope: QueryBuilder::with_arguments("WITH candidates AS (", self.args),
            select: self.sql,
        }
    }
}

impl PageQuery {
    pub fn finish(mut self) -> QueryBuilder<Postgres> {
        self.scope.push(") ").push(self.select.as_ref());
        self.scope
    }
}

impl Filters {
    pub(crate) fn page<E: SearchEntity>(&self, size: u32) -> Result<PageQuery, String> {
        self.select::<E>(size, false).map(Select::page)
    }

    pub(super) fn select<E: SearchEntity>(
        &self,
        size: u32,
        descending: bool,
    ) -> Result<Select, String> {
        let mut entries = self.entries.clone();
        entries.push(("size".into(), size.to_string()));
        if descending {
            entries.push(("orderBy".into(), "id:desc".into()));
        }
        let raw = RawParams::from_entries(entries, POLICY.limits()).map_err(invalid)?;
        let query = ParamParser::new(&POLICY)
            .and_then(|parser| parser.parse::<E>(&raw))
            .map_err(invalid)?;
        let server = ServerScope::unrestricted();
        let plan = QueryPlan::new(&query, &server, QueryTarget::TypedList).map_err(invalid)?;
        let rendered = PgRenderer.render_list(&plan).map_err(invalid)?;
        let mut args = PgArguments::default();
        for bind in rendered.binds {
            match bind {
                PgBindValue::Scalar(ScalarValue::Text(v)) => args.add(v),
                PgBindValue::Scalar(ScalarValue::I64(v)) => args.add(v),
                PgBindValue::Scalar(ScalarValue::Bool(v)) => args.add(v),
                PgBindValue::Scalar(ScalarValue::ArrayText(v)) => args.add(v),
                PgBindValue::Array(list) => {
                    let values = list
                        .values
                        .into_iter()
                        .map(|v| match v {
                            ScalarValue::Text(text) => Ok(text),
                            _ => Err("Invalid list type."),
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    args.add(values)
                }
                _ => return Err("Invalid filter type.".into()),
            }
            .map_err(invalid)?;
        }
        Ok(Select {
            args,
            sql: rendered.sql,
        })
    }
}

fn invalid(error: impl ToString) -> String {
    error.to_string()
}
