mod drafts;
mod editor;
mod validation;

pub(crate) use self::{
    drafts::{DRAFT_LIMIT, DraftItem, draft, save},
    validation::{Validation, validate},
};

use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use trakkin_mappings_index::LINKS;
use trakkin_mappings_language::{
    Composition, Digest, ExpressionForm, Identifier, NativeRef, Operator, Polarity, Relation,
    SelectionForm, StatementForm, apply_form, replace_statement,
};
use trakkin_mappings_source::{
    projection::{alignment, domains},
    storage::{filters::search_term, search::Search, with_observations},
};

use self::{
    editor::{
        EditContext, MappingDraft, MappingEntry, MappingPositions, entries, mapping_entry,
        position_cursor,
    },
    validation::{MappingCheck, check_edit, check_expected, validate_edit},
};
use crate::{
    auth,
    record::{RECORD_LIMITS, parse_record},
    response::{WebError, WebResult, index_error},
    state::{App, WebState},
    suggestions,
};

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PickerQuery {
    q: String,
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PositionsQuery {
    #[param(value_type = String)]
    reference: NativeRef,
    #[param(value_type = String)]
    target: Identifier,
    cursor: Option<String>,
}

#[derive(Default, Deserialize, Serialize, utoipa::IntoParams, utoipa::ToSchema)]
#[into_params(parameter_in = Query)]
pub(crate) struct ComposeQuery {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[param(value_type = Option<String>)]
    #[schema(value_type = Option<String>)]
    pub(crate) edit: Option<Digest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[param(value_type = Option<String>)]
    #[schema(value_type = Option<String>)]
    pub(crate) staged: Option<Digest>,
    /// The side to start with, as in a mapping statement.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) left: Option<String>,
    /// The other side to start with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) right: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[param(value_type = Option<String>)]
    #[schema(value_type = Option<String>)]
    pub(crate) suggestion: Option<Digest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) negative: Option<bool>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Composer {
    context: EditContext,
    draft: MappingDraft,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[schema(as = EditAction)]
#[serde(rename_all = "lowercase")]
enum Action {
    Check,
    Stage,
    Remove,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Edit {
    csrf: String,
    action: Action,
    context: EditContext,
    #[serde(default)]
    text: String,
    form: Option<StatementForm>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct Remove {
    csrf: String,
    #[schema(value_type = String)]
    key: Digest,
    version: i64,
}

#[utoipa::path(
    get, path = "/api/picker",
    operation_id = "pickEntries",
    summary = "Find entries by title or native reference",
    params(PickerQuery),
    responses(
        (status = 200, description = "Find entries by title or native reference", body = Vec<MappingEntry>),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub async fn picker(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<PickerQuery>,
) -> WebResult<Json<Vec<MappingEntry>>> {
    auth::required(&app, &headers).await?;
    let matches = if let Ok(reference) = query.q.parse::<NativeRef>() {
        app.catalog
            .lookup(&[reference])
            .await?
            .into_values()
            .filter(|entry| entry.state == "Present")
            .filter_map(|entry| entry.document)
            .collect()
    } else {
        let search = Search {
            term: search_term(&query.q).map_err(WebError::bad)?,
            links: LINKS,
            ..Search::default()
        };
        app.catalog.search(&search, None, 12).await?.entries
    };
    Ok(Json(matches.iter().map(mapping_entry).collect()))
}

#[utoipa::path(
    get, path = "/api/compose/positions",
    operation_id = "getPositions",
    summary = "List positions within a source entry",
    params(PositionsQuery),
    responses(
        (status = 200, description = "List positions within a source entry", body = MappingPositions),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub async fn positions(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<PositionsQuery>,
) -> WebResult<Json<MappingPositions>> {
    auth::required(&app, &headers).await?;
    let cursor = query
        .cursor
        .as_deref()
        .map(|cursor| {
            position_cursor(cursor).ok_or_else(|| WebError::bad("Invalid position cursor."))
        })
        .transpose()?;
    if domains(query.reference.namespace()).is_none() {
        return Err(WebError::bad(
            "No source listing is available for this selection.",
        ));
    }
    let url = app.database_url.clone();
    let offset = cursor.map(|(_, offset)| offset.to_owned());
    let page = trakkin_mappings_source::registry::blocking(move || {
        with_observations(&url, |reader| {
            alignment::page(reader, &query.reference, &query.target, offset.as_deref())
        })
    })
    .await?
    .map_err(|_| WebError::unavailable("Structural evidence is incomplete or being refreshed."))?;
    if cursor.is_some_and(|(revision, _)| revision != page.revision) {
        return Err(WebError::conflict(
            "The source listing changed. Reload the first page.",
        ));
    }
    Ok(Json(MappingPositions::from(page)))
}

#[utoipa::path(
    get, path = "/api/compose",
    operation_id = "getComposer",
    summary = "Open a draft, suggestion or reviewed mapping for editing",
    params(ComposeQuery),
    responses(
        (status = 200, description = "Open a draft, suggestion or reviewed mapping for editing", body = Composer),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub async fn compose(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<ComposeQuery>,
) -> WebResult<Json<Composer>> {
    let user = auth::required(&app, &headers).await?;
    let (version, edits) = draft(&app, user.id).await?;
    let mut context = EditContext {
        version,
        ..Default::default()
    };
    let mut text = String::new();
    if let Some(key) = query.staged {
        let item = edits
            .iter()
            .find(|item| item.key == key)
            .ok_or_else(|| WebError::new(StatusCode::NOT_FOUND, "Draft item not found."))?;
        context.original = item.original.clone();
        context.expected = item.expected.clone();
        text = item.text.clone().unwrap_or_default();
        context.staged = Some(key);
        context.suggestion = item.proposal.clone();
    } else if let Some(id) = query.edit {
        let (_, assertion) = app.index.get(&id, None).await.map_err(index_error)?;
        let assertion = assertion
            .ok_or_else(|| WebError::new(StatusCode::NOT_FOUND, "Reviewed assertion not found."))?;
        context.original = Some(id);
        context.expected = Some(assertion.record_token);
        text = assertion.source;
    } else if let Some(key) = query.suggestion {
        let mut proposals = suggestions::current(&app, std::slice::from_ref(&key)).await?;
        text = proposals.pop().expect("one requested suggestion").statement;
        if query.negative == Some(true) {
            let record = parse_record(&text)?;
            let mut statement = record.statement().clone();
            statement.operator.polarity = Polarity::Reject;
            text = replace_statement(&text, &statement, RECORD_LIMITS).map_err(WebError::bad)?;
        }
        context.suggestion = Some(key);
    }
    let form = if text.trim().is_empty() {
        let sides = (query.left.is_some() || query.right.is_some()).then(|| {
            Ok::<_, WebError>(StatementForm {
                operator: Operator {
                    relation: Relation::Eq,
                    polarity: Polarity::Assert,
                },
                left: side(query.left)?,
                right: side(query.right)?,
            })
        });
        sides.transpose()?
    } else {
        parse_record(&text)
            .ok()
            .map(|record| StatementForm::from(record.statement()))
    };
    let entries = match &form {
        Some(form) => entries(&app, form.references()).await?,
        None => Default::default(),
    };
    Ok(Json(Composer {
        context,
        draft: MappingDraft {
            text,
            form,
            entries,
        },
    }))
}

#[utoipa::path(
    post, path = "/api/compose",
    operation_id = "editMapping",
    summary = "Check a mapping, or stage an edit or removal",
    request_body = Edit,
    responses(
        (status = 200, description = "Check result", body = MappingCheck),
        (status = 204, description = "Change saved"),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub async fn edit(
    State(app): State<WebState>,
    headers: HeaderMap,
    Json(edit): Json<Edit>,
) -> WebResult<Response> {
    let user = auth::required(&app, &headers).await?;
    auth::check_csrf(&user, &edit.csrf)?;
    let context = edit.context;
    match edit.action {
        Action::Check => {
            let checked = check_edit(&app, &context, &edit.text, edit.form.as_ref()).await?;
            Ok(Json(checked).into_response())
        }
        Action::Stage => {
            let text = match &edit.form {
                Some(form) => apply_form(&edit.text, form, RECORD_LIMITS).map_err(WebError::bad)?,
                None => edit.text,
            };
            let item = validate_edit(&app, &context, &text).await?;
            let (version, mut edits) = draft(&app, user.id).await?;
            if context.version != version {
                return Err(WebError::conflict("The draft changed. Reopen this editor."));
            }
            edits.retain(|edit| {
                Some(&edit.key) != context.staged.as_ref() && edit.identity() != item.identity()
            });
            if edits.iter().any(|edit| edit.key == item.key) {
                return Err(WebError::conflict(
                    "Another edit in your draft already changes this mapping.",
                ));
            }
            edits.push(item);
            save(&app, &user, context.version, edits).await?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        Action::Remove => {
            let (_, mut edits) = draft(&app, user.id).await?;
            let item = reviewed_removal(&app, &context).await?;
            edits.retain(|other| {
                other.identity() != item.identity() && Some(&other.key) != context.staged.as_ref()
            });
            edits.push(item);
            save(&app, &user, context.version, edits).await?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
    }
}

fn side(expression: Option<String>) -> WebResult<ExpressionForm> {
    let Some(expression) = expression else {
        return Ok(ExpressionForm {
            mode: Composition::Single,
            selections: vec![SelectionForm::default()],
        });
    };
    let record = parse_record(&format!("{expression} <=> {expression}"))?;
    Ok(ExpressionForm::from(&record.statement().left))
}

async fn reviewed_removal(app: &App, context: &EditContext) -> WebResult<DraftItem> {
    let id = context
        .original
        .clone()
        .ok_or_else(|| WebError::bad("No reviewed assertion selected."))?;
    let expected = context
        .expected
        .clone()
        .ok_or_else(|| WebError::bad("Missing reviewed version."))?;
    check_expected(app, &app.require_revision().await?, &id, &expected).await?;
    Ok(DraftItem {
        key: id.clone(),
        original: Some(id),
        expected: Some(expected),
        text: None,
        findings: Vec::new(),
        proposal: None,
    })
}

#[utoipa::path(
    post, path = "/api/changes/remove",
    operation_id = "unstageMapping",
    summary = "Remove one edit from the current draft",
    request_body = Remove,
    responses(
        (status = 204, description = "Change saved"),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub async fn remove(
    State(app): State<WebState>,
    headers: HeaderMap,
    Json(form): Json<Remove>,
) -> WebResult<StatusCode> {
    let user = auth::required(&app, &headers).await?;
    auth::check_csrf(&user, &form.csrf)?;
    let (version, mut edits) = draft(&app, user.id).await?;
    if form.version != version {
        return Err(WebError::conflict("The draft changed. Reload Changes."));
    }
    edits.retain(|edit| edit.key != form.key);
    save(&app, &user, version, edits).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_mapping_starts_with_the_chosen_parts() {
        let several = "[example.left://item/1 :: episode(episode=1..3), example.left://item/2]";
        let form = side(Some(several.into())).unwrap();
        assert_eq!(form.mode, Composition::Ordered);
        assert_eq!(form.selections[0].target, "episode");
        assert_eq!(form.selections[1].reference, "example.left://item/2");

        assert_eq!(side(None).unwrap().selections, [SelectionForm::default()]);
        assert!(side(Some("example.left://item/1 <=> x".into())).is_err());
    }
}
