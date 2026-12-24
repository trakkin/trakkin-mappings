use sqlx::{Postgres, QueryBuilder};

use super::{
    Links, Operator,
    field::{Kind, Target},
};

#[derive(Clone, Debug)]
pub(super) struct Predicate {
    pub target: Target,
    pub kind: Kind,
    pub operator: Operator,
    pub values: Vec<String>,
}

#[derive(Clone, Copy)]
struct Operand<'a> {
    column: &'a str,
    before: &'static str,
    after: &'static str,
}

impl<'a> Operand<'a> {
    fn new(column: &'a str, kind: Kind) -> Self {
        Self {
            column,
            before: "",
            after: if kind == Kind::Text { "" } else { "::numeric" },
        }
    }

    fn folded(column: &'a str) -> Self {
        Self {
            column,
            before: "lower(",
            after: ")",
        }
    }
}

impl Predicate {
    pub fn push(&self, sql: &mut QueryBuilder<Postgres>, links: Links) {
        match self.opposite() {
            Some(opposite) => {
                sql.push("(");
                self.push_condition(sql, opposite, links);
                sql.push(") IS NOT TRUE");
            }
            None => self.push_condition(sql, self.operator, links),
        }
    }

    /// Either entry may match, but neither may be excluded.
    pub fn push_pair(&self, sql: &mut QueryBuilder<Postgres>, links: Links, sides: [&str; 2]) {
        if let Target::Row(_) = self.target {
            return self.push(sql, links);
        }
        let opposite = self.opposite();
        if opposite.is_some() {
            sql.push("NOT ");
        }
        sql.push(
            "EXISTS (SELECT FROM ingestion.native_projection entry WHERE entry.reference IN (",
        )
        .push(sides[0])
        .push(", ")
        .push(sides[1])
        .push(") AND ");
        self.push_condition(sql, opposite.unwrap_or(self.operator), links);
        sql.push(")");
    }

    /// Metadata belongs to one source, so excluding a value still selects only from that source.
    fn opposite(&self) -> Option<Operator> {
        match self.target {
            Target::Metadata { .. } => None,
            _ => self.operator.opposite(),
        }
    }

    fn push_condition(&self, sql: &mut QueryBuilder<Postgres>, operator: Operator, links: Links) {
        match &self.target {
            Target::Row(column) | Target::Entry(column) => {
                self.push_comparison(sql, operator, Operand::new(column, self.kind));
            }
            Target::Title => {
                self.push_comparison(sql, operator, Operand::folded("lower(entry.display_title)"));
            }
            Target::Year => self.push_years(sql, operator),
            Target::Links => {
                sql.push("EXISTS (SELECT FROM ")
                    .push(links.0)
                    .push(" link WHERE link.reference = entry.reference");
                if operator != Operator::Present {
                    sql.push(" AND link.sources && ")
                        .push_bind(self.values.clone());
                }
                sql.push(")");
            }
            Target::Metadata { source, id } => {
                sql.push("(entry.source = ")
                    .push_bind(source.clone())
                    .push(if operator == Operator::Missing {
                        " AND NOT EXISTS ("
                    } else {
                        " AND EXISTS ("
                    })
                    .push(
                        "SELECT FROM ingestion.field_values field
                         WHERE field.projection_id = entry.projection_id AND field.field_id = ",
                    )
                    .push(id);
                if !matches!(operator, Operator::Present | Operator::Missing) {
                    sql.push(" AND ");
                    let operand = if self.kind == Kind::Text {
                        Operand::folded("lower(field.content)")
                    } else {
                        Operand::new("field.amount", self.kind)
                    };
                    self.push_comparison(sql, operator, operand);
                }
                sql.push("))");
            }
        }
    }

    fn push_comparison(
        &self,
        sql: &mut QueryBuilder<Postgres>,
        operator: Operator,
        operand: Operand<'_>,
    ) {
        let (symbol, close) = match operator {
            Operator::Is => (" = ", ""),
            Operator::IsNot => (" <> ", ""),
            Operator::Contains | Operator::Matches => (" LIKE ", ""),
            Operator::AtLeast => (" >= ", ""),
            Operator::AtMost => (" <= ", ""),
            Operator::Between => (" BETWEEN ", ""),
            Operator::OneOf => (" IN (", ")"),
            Operator::NoneOf => (" NOT IN (", ")"),
            Operator::Present => (" IS NOT NULL", ""),
            Operator::Missing => (" IS NULL", ""),
        };
        sql.push(operand.column).push(symbol);
        for (index, value) in self.values.iter().enumerate() {
            if index > 0 {
                sql.push(if operator == Operator::Between {
                    " AND "
                } else {
                    ", "
                });
            }
            let value = match operator {
                Operator::Contains => contains_pattern(value),
                Operator::Matches => wildcard_pattern(value),
                _ => value.clone(),
            };
            sql.push(operand.before)
                .push_bind(value)
                .push(operand.after);
        }
        sql.push(close);
    }

    /// Ranges let the index on the first date find a year.
    fn push_years(&self, sql: &mut QueryBuilder<Postgres>, operator: Operator) {
        let ranges = match (operator, self.values.as_slice()) {
            (Operator::AtLeast, [from]) => vec![(Some(from), None)],
            (Operator::AtMost, [to]) => vec![(None, Some(to))],
            (Operator::Between, [from, to]) => vec![(Some(from), Some(to))],
            (_, []) => vec![(None, None)],
            (_, years) => years.iter().map(|year| (Some(year), Some(year))).collect(),
        };
        for (index, (from, to)) in ranges.into_iter().enumerate() {
            sql.push(if index == 0 { "(" } else { " OR " });
            sql.push("entry.first_date IS NOT NULL");
            if let Some(from) = from {
                sql.push(" AND entry.first_date >= make_date(")
                    .push_bind(from.clone())
                    .push("::integer, 1, 1)");
            }
            if let Some(to) = to {
                sql.push(" AND entry.first_date <= make_date(")
                    .push_bind(to.clone())
                    .push("::integer, 12, 31)");
            }
        }
        sql.push(")");
    }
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
    use super::*;

    #[test]
    fn contains_is_literal_and_only_matches_interprets_wildcards() {
        assert_eq!(wildcard_pattern(r"id_*\?100%?\*"), r"id\_%?100\%_*");
        assert_eq!(wildcard_pattern("a\\b\\"), r"a\\b\\");
        assert_eq!(wildcard_pattern(r"a\\*?"), r"a\\%_");
        assert_eq!(contains_pattern(r"id_*\?100%"), r"%id\_*\\?100\%%");
    }
}
