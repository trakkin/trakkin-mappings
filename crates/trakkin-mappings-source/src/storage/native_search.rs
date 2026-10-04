use serde::{Deserialize, Serialize};
use sqlx::{Postgres, QueryBuilder};
use trakkin_mappings_language::NativeRef;

use super::catalog::NativePage;
use crate::projection::observation_key;

#[derive(Debug, Deserialize, Serialize)]
pub struct SearchCursor(pub String, pub String);

pub struct NativeSearch<'a> {
    term: &'a str,
    namespace: Option<&'a str>,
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

impl<'a> NativeSearch<'a> {
    pub fn plain(term: &'a str) -> Self {
        Self {
            term,
            namespace: None,
        }
    }

    pub fn in_namespace(mut self, namespace: &'a str) -> Self {
        self.namespace = Some(namespace);
        self
    }

    pub(super) fn is_unfiltered(&self) -> bool {
        self.term.is_empty() && self.namespace.is_none()
    }

    pub(super) fn page_query(
        &self,
        after: Option<&SearchCursor>,
        limit: u32,
    ) -> QueryBuilder<Postgres> {
        let mut sql = QueryBuilder::new(
            "SELECT p.document, p.hash, p.source, p.key
             FROM ingestion.current_native p WHERE TRUE",
        );
        if let Some(after) = after {
            sql.push(" AND (p.source,p.key) > (")
                .push_bind(&after.0)
                .push(",")
                .push_bind(&after.1)
                .push(")");
        }
        if let Some(namespace) = self.namespace {
            sql.push(" AND p.source = ").push_bind(namespace);
        }
        if let Ok(reference) = self.term.parse::<NativeRef>() {
            sql.push(" AND p.source = ")
                .push_bind(reference.namespace().to_owned());
            if let Ok(key) = observation_key(&reference) {
                sql.push(" AND p.key = ").push_bind(key);
            } else {
                sql.push(" AND p.reference = ")
                    .push_bind(reference.to_string());
            }
        } else if !self.term.is_empty() {
            sql.push(" AND ");
            push_text_match(&mut sql, "p.search_terms", self.term);
        }
        sql.push(" ORDER BY p.source, p.key LIMIT ")
            .push_bind(i64::from(limit.clamp(1, NativePage::MAX_SIZE)) + 1);
        sql
    }
}
