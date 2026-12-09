use std::collections::BTreeMap;

use axum::{
    Json,
    extract::{Query, State},
    http::HeaderMap,
};
use serde::{Deserialize, Serialize};
use sqlx::{Postgres, QueryBuilder};
use trakkin_mappings_corpus::Commit;
use trakkin_mappings_discovery::{
    Tier,
    proposals::{Filter, Proposal},
};
use trakkin_mappings_index::Browse;
use trakkin_mappings_language::{Digest, EvaluationBudget, NativeRef, evaluate};
use trakkin_mappings_source::storage::{
    catalog::NativeDocument, filters::Schema, native_search::NativeSearch,
};
use trakkin_web::PublicUrl;

use crate::{
    auth,
    author::{self, ComposeQuery},
    explore::Entity,
    presentation::{self, Correspondence, Row, RowContent},
    record::parse_record,
    response::{WebError, WebResult},
    search::{Table, TableSearch, digest_cursor, native_cursor, page_size, timed},
    state::{App, WebState},
};

#[derive(Clone, Copy, Default, Eq, PartialEq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
enum Queue {
    #[default]
    Suggestions,
    Unmapped,
}

#[derive(Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReviewQuery {
    #[serde(default)]
    #[param(required = false)]
    queue: Queue,
    #[serde(default)]
    #[param(required = false)]
    q: String,
    #[serde(default)]
    #[param(required = false)]
    filter: String,
    #[serde(default)]
    #[param(required = false)]
    cursor: String,
    #[serde(default)]
    #[param(required = false)]
    item: String,
    #[param(value_type = Option<String>)]
    revision: Option<Commit>,
    limit: Option<u32>,
    structure: Option<bool>,
}

#[derive(Default, Serialize, utoipa::ToSchema)]
pub(crate) struct Review {
    kind: Queue,
    search_hints: Schema,
    rows: Vec<Row>,
    selected: String,
    back: String,
    #[schema(required = true)]
    next: Option<String>,
    #[schema(required = true)]
    entity: Option<Entity>,
    #[schema(required = true)]
    view: Option<Correspondence>,
    #[schema(required = true)]
    preview: Option<Comparison>,
    evidence: Vec<String>,
    statuses: Vec<String>,
    #[schema(required = true)]
    edit: Option<ComposeQuery>,
    #[schema(required = true)]
    negative: Option<ComposeQuery>,
    #[schema(required = true)]
    skip: Option<String>,
    #[schema(required = true)]
    previous: Option<String>,
    draft_version: i64,
    capacity: usize,
    #[schema(value_type = Vec<String>)]
    selectable: Vec<Digest>,
    acceptable: bool,
}

#[derive(Serialize, utoipa::ToSchema)]
struct Comparison {
    labels: Vec<(&'static str, String, String)>,
    mappings: Vec<Row>,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
enum SuggestionAction {
    Accept,
    Dismiss,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[schema(as = SuggestionDecision)]
pub struct Decision {
    csrf: String,
    #[schema(value_type = Vec<String>)]
    proposals: Vec<Digest>,
    action: SuggestionAction,
    version: i64,
}

impl Queue {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Suggestions => "suggestions",
            Self::Unmapped => "unmapped",
        }
    }
}

impl ReviewQuery {
    fn href(&self, public_url: &PublicUrl, revision: &Commit, cursor: &str, item: &str) -> String {
        public_url.href(
            "/contribute",
            &[
                ("queue", self.queue.as_str()),
                ("q", &self.q),
                ("filter", &self.filter),
                ("cursor", cursor),
                ("limit", &page_size(self.limit).to_string()),
                ("item", item),
                ("revision", revision.as_str()),
            ],
        )
    }

    fn selected<'a, T>(&self, rows: &'a [T], key: impl Fn(&T) -> String) -> Option<&'a T> {
        match self.item.as_str() {
            "" => None,
            "first" => rows.first(),
            id => rows.iter().find(|row| key(row) == id),
        }
    }
}

fn label(proposal: &Proposal) -> String {
    let tier = match proposal.tier {
        Tier::Commit => "Eligible",
        Tier::Propose => "Review",
    };
    match proposal.confidence {
        Some(score) => format!("{tier} \u{00b7} {score}%"),
        None => tier.into(),
    }
}

async fn load(app: &App, versions: &[Digest]) -> WebResult<Vec<Proposal>> {
    if versions.is_empty() {
        return Ok(Vec::new());
    }
    let revision = app.require_revision().await?;
    let rows = app
        .proposals
        .list(
            revision.as_str(),
            Filter {
                versions,
                review_only: app.auto_publish(),
                ..Filter::default()
            },
            &app.catalog.sources().await?,
            versions.len() as u32,
        )
        .await?
        .unwrap_or_default();
    if rows.len() != versions.len() {
        return Err(WebError::conflict(
            "A suggestion changed or is no longer available. Refresh the queue.",
        ));
    }
    Ok(rows)
}

pub(crate) async fn current(app: &App, versions: &[Digest]) -> WebResult<Vec<Proposal>> {
    let proposals = load(app, versions).await?;
    if proposals.iter().any(|proposal| !proposal.current) {
        return Err(WebError::conflict(
            "A suggestion is out of date. Wait for the next discovery run before accepting it.",
        ));
    }
    Ok(proposals)
}

#[utoipa::path(
    get, path = "/api/contribute",
    operation_id = "getQueue",
    summary = "Browse suggestions and entries without a direct mapping",
    params(ReviewQuery),
    responses(
        (status = 200, description = "Browse suggestions and entries without a direct mapping", body = Review),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub async fn queue(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<ReviewQuery>,
) -> WebResult<Json<Review>> {
    let user = auth::account(&app, &headers).await?;
    let table = match query.queue {
        Queue::Suggestions => Table::Suggestions,
        Queue::Unmapped => Table::Catalog,
    };
    let TableSearch {
        term,
        sources,
        filters,
        hints,
    } = table.search(&app, &query.q, &query.filter).await?;
    let mut page = Review {
        kind: query.queue,
        search_hints: hints,
        ..Review::default()
    };
    let Some(revision) = app.visible_revision().await? else {
        page.statuses
            .push("This server hasn't indexed the mapping repository yet.".into());
        return Ok(Json(page));
    };
    if query
        .revision
        .as_ref()
        .is_some_and(|expected| expected != &revision)
    {
        return Err(WebError::conflict(
            "The mappings changed. Reopen the contribution queue.",
        ));
    }
    let href = |cursor: &str, item: &str| query.href(&app.public_url, &revision, cursor, item);
    page.back = href(&query.cursor, "");
    let filters = match filters {
        Ok(filters) => filters,
        Err(message) => {
            page.statuses.push(message);
            return Ok(Json(page));
        }
    };
    let limit = page_size(query.limit);
    let next_cursor = if query.queue == Queue::Unmapped {
        let search = NativeSearch::plain(term).with_filters(filters);
        let cursor = native_cursor(&query.cursor)?;
        let result = timed(
            query.queue.as_str(),
            term,
            &query.filter,
            &query.cursor,
            app.index
                .unmapped_search(Some(&revision), &search, cursor.as_ref(), limit),
        )
        .await?;
        for doc in &result.records {
            page.rows.push(Row::native(
                doc,
                href(&query.cursor, doc.reference.as_str()),
            ));
        }
        if let Some(row) = query.selected(&page.rows, |row| row.key.clone()) {
            page.selected = row.key.clone();
            page.entity = Some(
                Entity::load(
                    &app,
                    &row.key.parse()?,
                    &sources,
                    Some(&revision),
                    query.structure == Some(true),
                )
                .await?,
            );
            page.statuses.push("No reviewed mapping links this entry directly to another title. Parts of it may still be mapped.".into());
        }
        result
            .next
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?
    } else {
        let mut staged = Vec::new();
        if let Some(user) = &user {
            let (version, draft) = author::draft(&app, user.id).await?;
            page.draft_version = version;
            if user.may(auth::Permission::Administer) {
                page.capacity = author::DRAFT_LIMIT.saturating_sub(draft.len());
            }
            staged = draft.into_iter().filter_map(|item| item.proposal).collect();
        }
        let pending = |sql: &mut QueryBuilder<Postgres>| {
            if let Some(user) = &user {
                sql.push(
                    " AND NOT EXISTS (SELECT 1 FROM mappings_web.dismissal d WHERE d.account = ",
                )
                .push_bind(user.id)
                .push(" AND d.proposal = version)");
            }
            if !staged.is_empty() {
                sql.push(" AND version <> ALL(")
                    .push_bind(staged.iter().map(ToString::to_string).collect::<Vec<_>>())
                    .push(")");
            }
        };
        let after = digest_cursor(&query.cursor)?;
        let results = timed(
            query.queue.as_str(),
            term,
            &query.filter,
            &query.cursor,
            app.proposals.list(
                revision.as_str(),
                Filter {
                    query: term,
                    visibility: Some(&pending),
                    filters,
                    review_only: app.auto_publish(),
                    after: after.as_ref(),
                    ..Filter::default()
                },
                &sources,
                limit + 1,
            ),
        )
        .await?;
        let Some(mut proposals) = results else {
            page.statuses
                .push("No discovery results are available for this revision.".into());
            return Ok(Json(page));
        };
        let next = if proposals.len() > limit as usize {
            proposals.pop();
            proposals.last().map(|last| last.id.to_string())
        } else {
            None
        };
        if page.capacity > 0 {
            page.selectable = proposals
                .iter()
                .filter(|proposal| proposal.current)
                .map(|proposal| proposal.version.clone())
                .collect();
        }
        page.suggestions(&app, &query, &revision, &proposals)
            .await?;
        next
    };
    if !query.item.is_empty() && query.item != "first" && page.selected.is_empty() {
        page.statuses
            .push("The selected item is no longer in this queue.".into());
    }
    page.next = next_cursor.as_ref().map(|cursor| href(cursor, ""));
    let next_item = next_cursor.as_ref().map(|cursor| href(cursor, "first"));
    (page.skip, page.previous) = neighbors(&page.rows, &page.selected, next_item.as_deref());
    Ok(Json(page))
}

impl Review {
    async fn suggestions(
        &mut self,
        app: &App,
        query: &ReviewQuery,
        revision: &Commit,
        proposals: &[Proposal],
    ) -> WebResult<()> {
        for proposal in proposals {
            let key = proposal.version.to_string();
            self.rows.push(Row {
                href: query.href(&app.public_url, revision, &query.cursor, &key),
                key,
                content: RowContent::mapping(proposal.statement.clone()),
                detail: if proposal.current {
                    label(proposal)
                } else {
                    "Out of date".into()
                },
            });
        }
        let metadata =
            presentation::enrich_mappings(app, self.rows.iter_mut().map(|row| &mut row.content))
                .await?;
        if let Some(proposal) = query.selected(proposals, |p| p.version.to_string()) {
            let doc = |reference: &NativeRef| {
                metadata
                    .get(reference)
                    .and_then(|entry| entry.document.as_ref())
            };
            let labels = compare(doc(&proposal.root), doc(&proposal.counterpart));
            let mut existing = BTreeMap::new();
            for reference in [proposal.root.as_str(), proposal.counterpart.as_str()] {
                let rows = app
                    .index
                    .browse(
                        &Browse {
                            expected: Some(revision),
                            query: reference,
                            root_only: true,
                            ..Default::default()
                        },
                        6,
                    )
                    .await?
                    .rows;
                for row in rows {
                    existing.insert(row.id.clone(), Row::mapping(row, &app.public_url, &[]));
                }
            }

            let statement = proposal.statement.as_str();
            let record = parse_record(statement)?;
            let evaluation = evaluate(&record, &mut EvaluationBudget::default());
            let meaning = evaluation.as_ref().ok();
            let mut view =
                presentation::correspondence(app, &record, statement.into(), meaning, 0).await?;
            if let Err(error) = evaluation {
                presentation::diagnostics(&mut view, &[error]);
            }
            view.label = "Proposed relationship";
            let mut mappings = existing.into_values().collect::<Vec<_>>();
            presentation::enrich_mappings(app, mappings.iter_mut().map(|row| &mut row.content))
                .await?;
            self.preview = Some(Comparison { labels, mappings });
            self.view = Some(view);
            if proposal.current {
                self.edit = Some(ComposeQuery {
                    suggestion: Some(proposal.version.clone()),
                    ..Default::default()
                });
                self.negative = Some(ComposeQuery {
                    suggestion: Some(proposal.version.clone()),
                    negative: Some(true),
                    ..Default::default()
                });
            }
            self.selected = proposal.version.to_string();
            self.acceptable = proposal.current;
            self.statuses.push(format!(
                "{} \u{00b7} Rule priority {}",
                label(proposal),
                proposal.priority
            ));
            self.evidence.push(proposal.rule.clone());
        }
        Ok(())
    }
}

fn neighbors(rows: &[Row], selected: &str, next: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(index) = rows.iter().position(|row| row.key == selected) else {
        return (None, None);
    };
    (
        rows.get(index + 1)
            .map(|row| row.href.clone())
            .or_else(|| next.map(str::to_owned)),
        index
            .checked_sub(1)
            .and_then(|index| rows.get(index))
            .map(|row| row.href.clone()),
    )
}

fn compare(
    left: Option<&NativeDocument>,
    right: Option<&NativeDocument>,
) -> Vec<(&'static str, String, String)> {
    let meta = |doc: Option<&NativeDocument>, field| {
        doc.and_then(|doc| match field {
            "Kind" => doc.kind.clone(),
            "Year" => doc.year.map(|year| year.to_string()),
            "Status" => doc.status.clone(),
            _ => None,
        })
        .unwrap_or_else(|| "Unavailable".into())
    };
    ["Kind", "Year", "Status"]
        .into_iter()
        .map(|field| (field, meta(left, field), meta(right, field)))
        .collect()
}

#[utoipa::path(
    post, path = "/api/contribute",
    operation_id = "decideSuggestion",
    summary = "Stage selected suggestions or dismiss one suggestion",
    request_body = Decision,
    responses(
        (status = 204, description = "Change saved"),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub async fn decide(
    State(app): State<WebState>,
    headers: HeaderMap,
    Json(form): Json<Decision>,
) -> WebResult<axum::http::StatusCode> {
    let account = auth::required(&app, &headers).await?;
    auth::check_csrf(&account, &form.csrf)?;
    if form.proposals.is_empty() || form.proposals.len() > author::DRAFT_LIMIT {
        return Err(WebError::bad("Choose suggestions that fit in one draft."));
    }
    if form.proposals.len() > 1 && !account.may(auth::Permission::Administer) {
        return Err(WebError::new(
            axum::http::StatusCode::FORBIDDEN,
            "Only administrators can stage multiple suggestions.",
        ));
    }
    match form.action {
        SuggestionAction::Dismiss => {
            let [version] = form.proposals.as_slice() else {
                return Err(WebError::bad("Dismiss one suggestion at a time."));
            };
            load(&app, &form.proposals).await?;
            sqlx::query(
                r#"
INSERT INTO mappings_web.dismissal (account, proposal) VALUES (
    $1, $2
) ON CONFLICT DO NOTHING
"#,
            )
            .bind(account.id)
            .bind(version.to_string())
            .execute(&app.pool)
            .await?;
        }
        SuggestionAction::Accept => {
            let (version, mut edits) = author::draft(&app, account.id).await?;
            if form.version != version {
                return Err(WebError::conflict(
                    "Your draft changed. Reload the review queue.",
                ));
            }
            if edits.len() + form.proposals.len() > author::DRAFT_LIMIT {
                return Err(WebError::bad(
                    "Choose fewer suggestions or remove edits from your draft.",
                ));
            }
            for proposal in current(&app, &form.proposals).await? {
                let item = author::validate(
                    &app,
                    &proposal.statement,
                    author::Validation::suggestion(proposal.version),
                )
                .await?;
                if edits.iter().any(|other| other.key == item.key) {
                    return Err(WebError::conflict("This mapping is already in your draft."));
                }
                edits.push(item);
            }
            author::save(&app, &account, version, edits).await?;
        }
    }
    Ok(axum::http::StatusCode::NO_CONTENT)
}
