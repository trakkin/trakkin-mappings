use sqlx::{Postgres, QueryBuilder};
use trakkin_mappings_language::Digest;
use trakkin_mappings_source::storage::native_search::push_text_match;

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
        push_text_match(sql, "a.statement_terms", self.term);
    }
}
