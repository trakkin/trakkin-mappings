use std::collections::BTreeSet;

use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, Serialize};
use sqlx::{Postgres, QueryBuilder};
use trakkin_mappings_discovery::{
    Tier, evidence,
    proposals::{self, Pair, Proposal, Queue},
};
use trakkin_mappings_language::Digest;
use trakkin_mappings_source::{
    projection::capitalized,
    storage::{catalog::NativeDocument, filters::Schema},
};

use crate::{
    auth,
    author::{self, ComposeQuery},
    mappings::{Comparison, compare},
    places::Entries,
    presentation::Entry,
    record::parse_record,
    response::{WebError, WebResult},
    search::SearchQuery,
    state::{App, WebState},
};

#[derive(Default, Serialize, utoipa::ToSchema)]
pub(crate) struct Suggestions {
    search_hints: Schema,
    pairs: Vec<SuggestedPair>,
    #[schema(required = true)]
    total: Option<i64>,
    #[schema(required = true)]
    next: Option<String>,
    draft_version: i64,
    capacity: usize,
    #[schema(required = true)]
    error: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct SuggestedPair {
    left: Entry,
    right: Entry,
    operator: &'static str,
    evidence: Vec<String>,
    #[schema(value_type = Vec<String>)]
    proposals: Vec<Digest>,
    current: bool,
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct SuggestionQuery {
    /// The proposals of one pair, separated by commas.
    proposals: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Suggestion {
    evidence: Vec<String>,
    facts: Vec<Fact>,
    mappings: Vec<SuggestedMapping>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct Fact {
    label: String,
    #[schema(required = true)]
    left: Option<String>,
    #[schema(required = true)]
    right: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct SuggestedMapping {
    #[schema(value_type = String)]
    proposal: Digest,
    comparison: Comparison,
    #[schema(required = true)]
    confidence: Option<i64>,
    eligible: bool,
    current: bool,
    edit: ComposeQuery,
    deny: ComposeQuery,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
enum SuggestionAction {
    Accept,
    Dismiss,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[schema(as = SuggestionDecision)]
pub(crate) struct Decision {
    csrf: String,
    #[schema(value_type = Vec<String>)]
    proposals: Vec<Digest>,
    action: SuggestionAction,
    version: i64,
}

#[utoipa::path(
    get, path = "/api/suggestions",
    operation_id = "listSuggestions",
    summary = "Search the pairs of entries that discovery suggests to map",
    params(SearchQuery),
    responses(
        (status = 200, description = "Search the pairs of entries that discovery suggests to map", body = Suggestions),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn suggestions(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<SearchQuery>,
) -> WebResult<Json<Suggestions>> {
    let review_only = app.auto_publish();
    let user = auth::account(&app, &headers).await?;
    let (search_hints, search) = query.prepare(&app, proposals::fields(review_only)).await?;
    let mut page = Suggestions {
        search_hints,
        ..Suggestions::default()
    };
    let search = match search {
        Ok(search) => search,
        Err(message) => {
            page.error = Some(message);
            return Ok(Json(page));
        }
    };
    let Some(revision) = app.visible_revision().await? else {
        page.error = Some("This server hasn't indexed the mapping repository yet.".into());
        return Ok(Json(page));
    };
    let mut staged = Vec::new();
    if let Some(user) = &user {
        let (version, draft) = author::draft(&app, user.id).await?;
        page.draft_version = version;
        page.capacity = author::DRAFT_LIMIT.saturating_sub(draft.len());
        staged = draft.into_iter().filter_map(|item| item.proposal).collect();
    }
    let pending = |sql: &mut QueryBuilder<Postgres>| {
        if let Some(user) = &user {
            sql.push(" AND NOT EXISTS (SELECT 1 FROM mappings_web.dismissal d WHERE d.account = ")
                .push_bind(user.id)
                .push(" AND d.proposal = proposal.version)");
        }
        if !staged.is_empty() {
            sql.push(" AND proposal.version <> ALL(")
                .push_bind(staged.iter().map(ToString::to_string).collect::<Vec<_>>())
                .push(")");
        }
    };
    let queue = Queue {
        search,
        visibility: Some(&pending),
        review_only,
    };
    let start = query.cursor()?.unwrap_or(0);
    let pairs = app
        .proposals
        .pairs(revision.as_str(), &queue, start, query.size());
    match query.run("suggestions", pairs).await? {
        Ok(Some(found)) => {
            let references = found
                .pairs
                .iter()
                .flat_map(|pair| [&pair.root, &pair.counterpart])
                .cloned()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            let entries = app.catalog.lookup(&references).await?;
            page.total = Some(found.total);
            page.next = found.next.map(|next| next.to_string());
            page.pairs = found
                .pairs
                .into_iter()
                .map(|pair| SuggestedPair::new(pair, &entries))
                .collect::<WebResult<_>>()?;
        }
        Ok(None) => page.error = Some("Discovery hasn't finished its first run yet.".into()),
        Err(message) => page.error = Some(message),
    }
    Ok(Json(page))
}

#[utoipa::path(
    get, path = "/api/suggestion",
    operation_id = "getSuggestion",
    summary = "Compare two entries and the mappings suggested for them",
    params(SuggestionQuery),
    responses(
        (status = 200, description = "Compare two entries and the mappings suggested for them", body = Suggestion),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn suggestion(
    State(app): State<WebState>,
    Query(query): Query<SuggestionQuery>,
) -> WebResult<Json<Suggestion>> {
    let versions = query
        .proposals
        .split(',')
        .take(author::DRAFT_LIMIT)
        .map(str::parse)
        .collect::<Result<Vec<_>, _>>()
        .map_err(WebError::bad)?;
    let found = load(&app, &versions).await?;
    let Some(Proposal {
        root, counterpart, ..
    }) = found.first()
    else {
        return Err(WebError::bad("Choose a suggestion."));
    };
    let entries = app
        .catalog
        .lookup(&[root.clone(), counterpart.clone()])
        .await?;
    let [left, right] = [root, counterpart].map(|reference| {
        entries
            .get(reference)
            .and_then(|entry| entry.document.as_ref())
    });
    let facts = facts(left, right);
    let statements = found
        .iter()
        .map(|proposal| proposal.statement.clone())
        .collect::<Vec<_>>();
    let comparisons = compare(&app, &statements).await?;
    Ok(Json(Suggestion {
        evidence: reasons(&found)?,
        facts,
        mappings: found
            .into_iter()
            .zip(comparisons)
            .map(|(proposal, comparison)| SuggestedMapping {
                edit: ComposeQuery {
                    suggestion: Some(proposal.version.clone()),
                    ..ComposeQuery::default()
                },
                deny: ComposeQuery {
                    suggestion: Some(proposal.version.clone()),
                    negative: Some(true),
                    ..ComposeQuery::default()
                },
                proposal: proposal.version,
                comparison,
                confidence: proposal.confidence,
                eligible: proposal.tier == Tier::Commit,
                current: proposal.current,
            })
            .collect(),
    }))
}

#[utoipa::path(
    post, path = "/api/suggestions",
    operation_id = "decideSuggestions",
    summary = "Stage or dismiss suggestions",
    request_body = Decision,
    responses(
        (status = 204, description = "Change saved"),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn decide(
    State(app): State<WebState>,
    headers: HeaderMap,
    Json(form): Json<Decision>,
) -> WebResult<StatusCode> {
    let account = auth::required(&app, &headers).await?;
    auth::check_csrf(&account, &form.csrf)?;
    if form.proposals.is_empty() || form.proposals.len() > author::DRAFT_LIMIT {
        return Err(WebError::bad("Choose suggestions that fit in one draft."));
    }
    let proposals = load(&app, &form.proposals).await?;
    let pairs = proposals
        .iter()
        .map(|proposal| (&proposal.root, &proposal.counterpart))
        .collect::<BTreeSet<_>>();
    if pairs.len() > 1 && !account.may(auth::Permission::Administer) {
        return Err(WebError::new(
            StatusCode::FORBIDDEN,
            "Only administrators can decide on several suggestions at once.",
        ));
    }
    match form.action {
        SuggestionAction::Dismiss => {
            sqlx::query(
                "INSERT INTO mappings_web.dismissal (account, proposal)
                 SELECT $1 AS account, proposal FROM unnest($2::text[]) AS proposal
                 ON CONFLICT DO NOTHING",
            )
            .bind(account.id)
            .bind(
                proposals
                    .iter()
                    .map(|proposal| proposal.version.to_string())
                    .collect::<Vec<_>>(),
            )
            .execute(&app.pool)
            .await?;
        }
        SuggestionAction::Accept => {
            let (version, mut edits) = author::draft(&app, account.id).await?;
            if form.version != version {
                return Err(WebError::conflict(
                    "Your draft changed. Reload the suggestions.",
                ));
            }
            if edits.len() + proposals.len() > author::DRAFT_LIMIT {
                return Err(WebError::bad(
                    "Choose fewer suggestions or remove edits from your draft.",
                ));
            }
            for proposal in up_to_date(proposals)? {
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
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn current(app: &App, versions: &[Digest]) -> WebResult<Vec<Proposal>> {
    up_to_date(load(app, versions).await?)
}

async fn load(app: &App, versions: &[Digest]) -> WebResult<Vec<Proposal>> {
    let revision = app.require_revision().await?;
    let found = app
        .proposals
        .find(revision.as_str(), versions, app.auto_publish())
        .await?;
    if found.len() != versions.len() {
        return Err(WebError::conflict(
            "A suggestion changed or is no longer available. Reload the suggestions.",
        ));
    }
    Ok(found)
}

fn up_to_date(proposals: Vec<Proposal>) -> WebResult<Vec<Proposal>> {
    if proposals.iter().any(|proposal| !proposal.current) {
        return Err(WebError::conflict(
            "A suggestion is out of date. Wait for the next discovery run before accepting it.",
        ));
    }
    Ok(proposals)
}

impl SuggestedPair {
    fn new(pair: Pair, entries: &Entries) -> WebResult<Self> {
        let strongest = parse_record(&pair.proposals[0].statement)?;
        Ok(Self {
            left: Entry::resolve(&pair.root, entries),
            right: Entry::resolve(&pair.counterpart, entries),
            operator: strongest.statement().operator.as_str(),
            evidence: reasons(&pair.proposals)?,
            current: pair.proposals.iter().all(|proposal| proposal.current),
            proposals: pair
                .proposals
                .into_iter()
                .map(|proposal| proposal.version)
                .collect(),
        })
    }
}

fn reasons(proposals: &[Proposal]) -> WebResult<Vec<String>> {
    let mut reasons = Vec::new();
    for proposal in proposals {
        for reason in evidence(&parse_record(&proposal.statement)?) {
            if !reasons.contains(&reason) {
                reasons.push(reason);
            }
        }
    }
    Ok(reasons)
}

fn facts(left: Option<&NativeDocument>, right: Option<&NativeDocument>) -> Vec<Fact> {
    let both = |label: String, value: &dyn Fn(&NativeDocument) -> Option<String>| Fact {
        label,
        left: left.and_then(value),
        right: right.and_then(value),
    };
    let counted = [left, right]
        .into_iter()
        .flatten()
        .flat_map(|document| document.counts.keys())
        .collect::<BTreeSet<_>>();
    [
        both("Type".into(), &|document| {
            document.type_label().map(str::to_owned)
        }),
        both("Year".into(), &|document| {
            document.year.map(|year| year.to_string())
        }),
        both("Status".into(), &|document| document.status.clone()),
    ]
    .into_iter()
    .chain(counted.into_iter().map(|name| {
        both(format!("{}s", capitalized(name)), &|document| {
            document.counts.get(name).map(u64::to_string)
        })
    }))
    .filter(|fact| fact.left.is_some() || fact.right.is_some())
    .collect()
}
