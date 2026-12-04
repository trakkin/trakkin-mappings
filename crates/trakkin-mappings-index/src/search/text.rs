use sqlx::{Postgres, QueryBuilder};
use trakkin_mappings_language::Digest;
use trakkin_mappings_source::storage::filters::push_text_match;

use super::REFERENCE_JOIN;

pub(super) struct Text<'a> {
    term: &'a str,
    key: Digest,
    sources: &'a [String],
    root_only: bool,
}

impl<'a> Text<'a> {
    pub fn new(term: &'a str, sources: &'a [String], root_only: bool) -> Self {
        Self {
            term,
            key: Digest::of_bytes(term.as_bytes()),
            sources,
            root_only,
        }
    }

    pub fn push_check(&self, sql: &mut QueryBuilder<Postgres>) {
        sql.push(" AND (");
        if !self.root_only {
            self.push_statement(sql);
            sql.push(" OR ");
        }
        sql.push(
            "EXISTS (SELECT 1 FROM corpus.native_reference r
            WHERE r.generation = a.generation AND r.id = a.id",
        );
        self.restrict_roots(sql);
        sql.push(" AND (");
        self.push_key(sql);
        if !self.sources.is_empty() {
            sql.push(
                " OR EXISTS (SELECT 1 FROM ingestion.current_native p
                WHERE p.reference = r.reference AND ",
            );
            self.push_title(sql);
            sql.push(" OFFSET 0)");
        }
        sql.push(") OFFSET 0))");
    }

    pub fn push_ids(&self, sql: &mut QueryBuilder<Postgres>, generation: i64) {
        sql.push("SELECT r.id FROM corpus.native_reference r WHERE r.generation = ")
            .push_bind(generation);
        self.restrict_roots(sql);
        sql.push(" AND ");
        self.push_key(sql);
        if !self.root_only {
            sql.push(" UNION SELECT a.id FROM corpus.assertion a WHERE a.generation = ")
                .push_bind(generation)
                .push(" AND ");
            self.push_statement(sql);
        }
        if !self.sources.is_empty() {
            sql.push(
                " UNION SELECT r.id FROM ingestion.current_native p
                JOIN corpus.native_reference r ON ",
            )
            .push(REFERENCE_JOIN)
            .push(" WHERE r.generation = ")
            .push_bind(generation);
            self.restrict_roots(sql);
            sql.push(" AND ");
            self.push_title(sql);
        }
    }

    fn restrict_roots(&self, sql: &mut QueryBuilder<Postgres>) {
        if self.root_only {
            sql.push(" AND r.authored");
        }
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

    fn push_title(&self, sql: &mut QueryBuilder<Postgres>) {
        sql.push("p.source = ANY(")
            .push_bind(self.sources)
            .push(") AND ");
        push_text_match(sql, "p.search_terms", self.term);
    }
}
