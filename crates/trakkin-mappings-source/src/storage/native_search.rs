use serde::{Deserialize, Serialize};
use sift_query::{FilterOnly, SearchEntity};
use trakkin_mappings_language::NativeRef;

use super::{
    catalog::NativePage,
    filters::{Field, Filters, PageQuery, push_text_match},
};
use crate::projection::observation_key;

#[derive(Debug, Deserialize, Serialize)]
pub struct SearchCursor(pub String, pub String);

#[derive(SearchEntity)]
#[search_entity(
    from = "candidates",
    stable_order = "namespace:asc,key:asc",
    max_page_size = 101
)]
#[allow(dead_code)]
struct NativeRow {
    #[search_field(filterable = false)]
    document: Vec<u8>,
    #[search_field(filterable = false)]
    hash: Vec<u8>,
    #[search_field(name = "namespace", sortable, operators = [Eq, Ne, Contain, OrLike, InList, NotIn])]
    source: String,
    #[search_field(sortable, filterable = false)]
    key: String,
    #[sqlx(skip)]
    #[search_field(operators = [Eq, Ne, Contain, OrLike, InList, NotIn])]
    domain: FilterOnly<String>,
    #[sqlx(skip)]
    #[search_field(name = "id", operators = [Eq, Ne, Contain, OrLike, InList, NotIn])]
    native_id: FilterOnly<String>,
    #[search_field(operators = [Eq, Ne, Contain, OrLike, InList, NotIn])]
    reference: String,
    #[sqlx(skip)]
    #[search_field(column = "media_class", operators = [Eq, Ne, InList, NotIn])]
    medium: FilterOnly<String>,
    #[sqlx(skip)]
    #[search_field(column = "display_title", operators = [Eq, Ne, Contain, OrLike, InList, NotIn, NotNull, IsNull])]
    title: FilterOnly<String>,
    #[sqlx(skip)]
    #[search_field(column = "source", operators = [NotNull], custom_operators = [
        "present", "missing", "text_eq", "text_ne", "text_ct", "text_ol", "text_il", "text_ni",
        "number_eq", "number_ne", "number_ge", "number_le", "number_bt", "number_il", "number_ni"
    ])]
    attribute: FilterOnly<String>,
}

pub struct NativeSearch<'a> {
    term: &'a str,
    namespace: Option<&'a str>,
    filters: Filters,
}

pub fn fields(sources: &[String], domains: &[String]) -> Vec<Field> {
    use NativeRowFields as F;
    vec![
        Field::column(F::TITLE, "Catalog", "Title"),
        Field::column(F::MEDIUM, "Catalog", "Medium")
            .choices(&[("video", "Video"), ("print", "Print")]),
        Field::column(F::SOURCE, "Identifiers", "Namespace").suggestions(sources),
        Field::column(F::NATIVE_ID, "Identifiers", "Native ID"),
        Field::column(F::REFERENCE, "Identifiers", "Reference"),
        Field::column(F::DOMAIN, "Identifiers", "Domain").suggestions(domains),
    ]
}

impl<'a> NativeSearch<'a> {
    pub fn plain(term: &'a str) -> Self {
        Self {
            term,
            namespace: None,
            filters: Filters::default(),
        }
    }

    pub fn with_filters(mut self, filters: Filters) -> Self {
        self.filters = filters;
        self
    }

    pub fn in_namespace(mut self, namespace: &'a str) -> Self {
        self.namespace = Some(namespace);
        self
    }

    pub(super) fn is_unfiltered(&self) -> bool {
        self.term.is_empty() && self.namespace.is_none() && self.filters.is_empty()
    }

    pub(super) fn page_query(
        &self,
        after: Option<&SearchCursor>,
        limit: u32,
    ) -> Result<PageQuery, String> {
        let mut page = self
            .filters
            .native_page::<NativeRow>(limit.clamp(1, NativePage::MAX_SIZE) + 1)?;
        let sql = &mut page.scope;
        sql.push("SELECT p.* FROM ingestion.current_native p WHERE TRUE");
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
            push_text_match(sql, "p.search_terms", self.term);
        }
        Ok(page)
    }
}
