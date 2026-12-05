mod text;

use sift_query::{FilterOnly, SearchEntity};
use sqlx::{Postgres, QueryBuilder, Transaction};
use trakkin_mappings_language::{Digest, NativeRef};
use trakkin_mappings_source::storage::filters::{Field, SearchPath, SearchScope, search_term};

use super::{Browse, BrowseRow, Error, REFERENCE_JOIN, Result, indexed_digest, reference_hash};
use text::Text;

#[derive(sqlx::FromRow, SearchEntity)]
#[search_entity(from = "candidates", stable_order = "id:asc", max_page_size = 101)]
#[allow(dead_code)]
struct Assertion {
    #[search_field(sortable, operators = [Eq, Ne, Contain, OrLike, InList, NotIn])]
    id: String,
    #[search_field(name = "statement", operators = [Eq, Ne, Contain, OrLike, InList, NotIn])]
    authored_statement: String,
    #[search_field(operators = [Eq, Ne, InList, NotIn])]
    operator: String,
    #[search_field(operators = [Eq, Ne, InList, NotIn])]
    mode: String,
    #[search_field(name = "shape", operators = [NotNull], custom_operators = ["tag_eq", "tag_ne", "tag_il", "tag_ni"])]
    shapes: Vec<String>,
    #[sqlx(skip)]
    #[search_field(name = "target", column = "NULLIF(targets, ARRAY[]::text[])", operators = [IsNull, NotNull], custom_operators = ["tag_eq", "tag_ne", "tag_ct", "tag_ol", "tag_il", "tag_ni"])]
    targets: FilterOnly<Vec<String>>,
    #[sqlx(skip)]
    #[search_field(name = "reference", operators = [NotNull], custom_operators = ["tag_eq", "tag_ne", "tag_ct", "tag_ol", "tag_il", "tag_ni"])]
    endpoint_references: FilterOnly<Vec<String>>,
    #[sqlx(skip)]
    #[search_field(column = "endpoint_references", operators = [NotNull], custom_operators = [
        "present", "missing", "text_eq", "text_ne", "text_ct", "text_ol", "text_il", "text_ni",
        "number_eq", "number_ne", "number_ge", "number_le", "number_bt", "number_il", "number_ni"
    ])]
    attribute: FilterOnly<Vec<String>>,
    #[sqlx(skip)]
    #[search_field(name = "leftNamespace", operators = [NotNull], custom_operators = ["tag_eq", "tag_ne", "tag_ct", "tag_ol", "tag_il", "tag_ni"])]
    left_sources: FilterOnly<Vec<String>>,
    #[sqlx(skip)]
    #[search_field(name = "rightNamespace", operators = [NotNull], custom_operators = ["tag_eq", "tag_ne", "tag_ct", "tag_ol", "tag_il", "tag_ni"])]
    right_sources: FilterOnly<Vec<String>>,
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

pub fn mapping_fields(sources: &[String]) -> Vec<Field> {
    use AssertionFields as F;
    vec![
        Field::column(F::ID, "Mapping", "Mapping ID"),
        Field::column(F::AUTHORED_STATEMENT, "Mapping", "Authored statement"),
        Field::column(F::OPERATOR, "Mapping", "Mapping operator").choices(&[
            ("<=>", "Bidirectional match"),
            ("=>", "Left-to-right match"),
            ("!<=>", "Bidirectional exclusion"),
            ("!=>", "Left-to-right exclusion"),
        ]),
        Field::column(F::MODE, "Mapping", "Alignment")
            .choices(&[("collective", "Collective"), ("positional", "Positional")]),
        Field::column(F::SHAPES, "Mapping", "Shape").choices(&[
            ("direct", "Direct"),
            ("structural", "Structural"),
            ("slice", "Slice"),
            ("composite", "Composite"),
        ]),
        Field::column(F::ENDPOINT_REFERENCES, "Endpoints", "Reference"),
        Field::column(F::TARGETS, "Endpoints", "Selector target"),
        Field::column(F::LEFT_SOURCES, "Endpoints", "Left namespace").suggestions(sources),
        Field::column(F::RIGHT_SOURCES, "Endpoints", "Right namespace").suggestions(sources),
    ]
}

impl<'a> Term<'a> {
    fn parse(query: &'a str, sources: &'a [String], root_only: bool) -> Result<Self> {
        let text = search_term(query).map_err(|message| Error::Invalid(message.into()))?;
        Ok(if text.is_empty() {
            Self::Empty
        } else if let Some(id) = mapping_id(text) {
            Self::Id(id)
        } else if let Ok(reference) = text.parse() {
            Self::Reference(reference)
        } else {
            Self::Text(Text::new(text, sources, root_only))
        })
    }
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
        generation: i64,
        size: u32,
        sources: &[String],
    ) -> Result<Vec<BrowseRow>> {
        let term = Term::parse(self.query, sources, self.root_only)?;
        let scope = match term {
            _ if self.axis.is_some() => SearchScope::Exact,
            Term::Id(_) | Term::Reference(_) => SearchScope::Exact,
            Term::Empty => SearchScope::Browse,
            Term::Text(_) => SearchScope::Text,
        };
        let page = self
            .filters
            .endpoint_page::<Assertion>(size, self.descending)
            .map_err(Error::Invalid)?;
        let rows = page
            .fetch(tx, scope, |sql, path| {
                self.push_candidates(sql, generation, &path);
                match &term {
                    Term::Empty => (),
                    Term::Id(id) => {
                        sql.push(" AND a.id = ").push_bind(id.to_string());
                    }
                    Term::Reference(reference) => self.push_reference(sql, generation, reference),
                    Term::Text(text) if matches!(path, SearchPath::TextIndex) => {
                        self.push_ids(sql, |sql| text.push_ids(sql, generation));
                    }
                    Term::Text(text) => text.push_check(sql),
                }
            })
            .await?;
        rows.into_iter().map(BrowseRow::try_from).collect()
    }

    fn push_candidates(
        &self,
        sql: &mut QueryBuilder<Postgres>,
        generation: i64,
        path: &SearchPath<'_>,
    ) {
        sql.push(
            "SELECT a.*, ARRAY(
                SELECT r.reference FROM corpus.native_reference r
                WHERE r.generation = a.generation AND r.id = a.id AND r.authored
            ) AS endpoint_references
            FROM (SELECT * FROM corpus.assertion WHERE generation = ",
        )
        .push_bind(generation);
        if let Some(after) = self.after {
            sql.push(if self.descending {
                " AND id < "
            } else {
                " AND id > "
            })
            .push_bind(after.to_string());
        }
        if let Some((root, axis, position)) = self.axis {
            sql.push(
                " AND id IN (SELECT x.id FROM corpus.anonymous_interval x WHERE x.generation = ",
            )
            .push_bind(generation)
            .push(" AND x.root_hash = ")
            .push_bind(reference_hash(root))
            .push(" AND x.axis_hash = ")
            .push_bind(Digest::of_bytes(axis.as_bytes()).to_string())
            .push(" AND x.lower_n < x.lower_d * (")
            .push_bind((i128::from(position) + 1).to_string())
            .push("::text::numeric) AND (x.upper_n IS NULL OR x.upper_n > x.upper_d * (")
            .push_bind(position.to_string())
            .push("::text::numeric)))");
        }
        path.push_window(sql);
        sql.push(") a WHERE TRUE");
        if let SearchPath::Metadata(hits) = path {
            self.push_ids(sql, |sql| {
                sql.push("SELECT DISTINCT r.id FROM (");
                hits.push(sql);
                sql.push(") p JOIN corpus.native_reference r ON ")
                    .push(REFERENCE_JOIN)
                    .push(" WHERE r.authored AND r.generation = ")
                    .push_bind(generation);
            });
        } else {
            for source in self.filters.required_sources() {
                sql.push(" AND (a.left_sources @> ARRAY[")
                    .push_bind(source)
                    .push("] OR a.right_sources @> ARRAY[")
                    .push_bind(source)
                    .push("])");
            }
        }
    }

    fn push_reference(
        &self,
        sql: &mut QueryBuilder<Postgres>,
        generation: i64,
        reference: &NativeRef,
    ) {
        sql.push(" AND a.id IN (SELECT r.id FROM corpus.native_reference r WHERE r.generation = ")
            .push_bind(generation)
            .push(" AND r.reference_hash = ")
            .push_bind(reference_hash(reference))
            .push(" AND r.reference = ")
            .push_bind(reference.as_str());
        if self.root_only {
            sql.push(" AND r.authored");
        }
        sql.push(")");
    }

    fn push_ids(
        &self,
        sql: &mut QueryBuilder<Postgres>,
        ids: impl FnOnce(&mut QueryBuilder<Postgres>),
    ) {
        sql.push(" AND a.id IN (");
        ids(sql);
        sql.push(if self.descending {
            " ORDER BY id DESC)"
        } else {
            " ORDER BY id)"
        });
    }
}
