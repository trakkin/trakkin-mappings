use sqlx::{Postgres, QueryBuilder};
use trakkin_mappings_language::Digest;

pub(super) struct Text<'a> {
    term: &'a str,
    key: Digest,
}

impl<'a> Text<'a> {
    pub fn new(term: &'a str) -> Self {
        Self {
            term,
            key: Digest::of_bytes(term.as_bytes()),
        }
    }

    pub fn push_ids(&self, sql: &mut QueryBuilder<Postgres>) {
        sql.push("SELECT r.id FROM corpus.native_reference r WHERE ");
        self.push_key(sql);
        sql.push(" UNION SELECT a.id FROM corpus.assertion a WHERE ");
        self.push_statement(sql);
    }

    fn push_key(&self, sql: &mut QueryBuilder<Postgres>) {
        sql.push("(r.native_key_hash = ")
            .push_bind(self.key.to_string())
            .push(" OR r.native_leaf_hash = ")
            .push_bind(self.key.to_string())
            .push(")");
    }

    fn push_statement(&self, sql: &mut QueryBuilder<Postgres>) {
        sql.push(
            r#"a.statement_terms @@ (
                SELECT string_agg(
                    '''' || replace(replace(lexeme, '\', '\\'), '''', '''''') || ''':*', ' & '
                )::tsquery
                FROM unnest(to_tsvector('simple', "#,
        )
        .push_bind(self.term)
        .push(")))");
    }
}
