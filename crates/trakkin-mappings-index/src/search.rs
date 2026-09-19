mod text;

use sqlx::{Postgres, QueryBuilder, Transaction};
use trakkin_mappings_language::{Digest, NativeRef};

use super::{Browse, BrowseRow, Error, Result, indexed_digest, reference_hash};
use text::Text;

#[derive(sqlx::FromRow)]
struct Assertion {
    id: String,
    authored_statement: String,
    operator: String,
    mode: String,
    shapes: Vec<String>,
}

enum Term<'a> {
    Empty,
    Id(Digest),
    Reference(NativeRef),
    Text(Text<'a>),
}

impl TryFrom<Assertion> for BrowseRow {
    type Error = Error;

    fn try_from(row: Assertion) -> Result<Self> {
        Ok(Self {
            id: indexed_digest(row.id)?,
            source: row.authored_statement,
            operator: row.operator,
            mode: row.mode,
            shapes: row.shapes,
        })
    }
}

impl<'a> Term<'a> {
    fn parse(query: &'a str) -> Result<Self> {
        let text = search_term(query)?;
        Ok(if text.is_empty() {
            Self::Empty
        } else if let Some(id) = mapping_id(text) {
            Self::Id(id)
        } else if let Ok(reference) = text.parse() {
            Self::Reference(reference)
        } else {
            Self::Text(Text::new(text))
        })
    }
}

pub fn search_term(text: &str) -> Result<&str> {
    if text.len() > 2048 || text.contains('\0') {
        return Err(Error::Invalid(
            "Search is too long or contains an invalid character.".into(),
        ));
    }
    Ok(text.trim())
}

fn mapping_id(text: &str) -> Option<Digest> {
    if let Ok(id) = text.parse() {
        return Some(id);
    }
    if text.len() == 64
        && let Ok(id) = format!("sha256:{text}").parse()
    {
        return Some(id);
    }
    let document = trakkin_mappings_language::parse(text).ok()?;
    let [record] = document.records() else {
        return None;
    };
    Some(record.assertion_id())
}

impl Browse<'_> {
    pub(super) async fn fetch(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        size: u32,
    ) -> Result<Vec<BrowseRow>> {
        let term = Term::parse(self.query)?;
        let mut sql = QueryBuilder::new(
            "SELECT a.id, a.authored_statement, a.operator, a.mode, a.shapes
             FROM corpus.assertion a WHERE a.id > ",
        );
        sql.push_bind(self.after.map(ToString::to_string).unwrap_or_default());
        match &term {
            Term::Empty => (),
            Term::Id(id) => {
                sql.push(" AND a.id = ").push_bind(id.to_string());
            }
            Term::Reference(reference) => push_reference(&mut sql, reference),
            Term::Text(text) => {
                sql.push(" AND a.id IN (");
                text.push_ids(&mut sql);
                sql.push(")");
            }
        }
        sql.push(" ORDER BY a.id LIMIT ").push_bind(i64::from(size));
        let rows: Vec<Assertion> = sql.build_query_as().fetch_all(&mut **tx).await?;
        rows.into_iter().map(BrowseRow::try_from).collect()
    }
}

fn push_reference(sql: &mut QueryBuilder<Postgres>, reference: &NativeRef) {
    sql.push(" AND a.id IN (SELECT r.id FROM corpus.native_reference r WHERE r.reference_hash = ")
        .push_bind(reference_hash(reference))
        .push(" AND r.reference = ")
        .push_bind(reference.as_str())
        .push(")");
}
