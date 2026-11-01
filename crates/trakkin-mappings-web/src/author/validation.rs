use std::collections::BTreeMap;

use serde::Serialize;
use trakkin_mappings_corpus::Commit;
use trakkin_mappings_language::{
    Digest, EvaluationBudget, Location, Polarity, Severity, StatementForm, apply_form, evaluate,
};
use trakkin_mappings_source::{projection::check, storage::with_observations};

use super::{
    drafts::DraftItem,
    editor::{EditContext, MappingEntry, entries},
};
use crate::{
    record::{RECORD_LIMITS, parse_record},
    response::{WebError, WebResult, index_error},
    review,
    state::App,
};

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct MappingCheck {
    #[schema(required = true)]
    record: Option<String>,
    #[schema(required = true)]
    form: Option<StatementForm>,
    entries: BTreeMap<String, MappingEntry>,
    diagnostics: Vec<MappingDiagnostic>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct MappingDiagnostic {
    severity: Severity,
    message: String,
    #[schema(required = true)]
    location: Option<Location>,
}

#[derive(Default)]
pub(crate) struct Validation<'a> {
    pub(super) original: Option<&'a Digest>,
    pub(super) expected: Option<&'a Digest>,
    pub(super) proposal: Option<Digest>,
}

impl MappingDiagnostic {
    fn error(message: String, location: Option<Location>) -> Self {
        Self {
            severity: Severity::Error,
            message,
            location,
        }
    }

    fn warning(message: String) -> Self {
        Self {
            severity: Severity::Warning,
            message,
            location: None,
        }
    }
}

impl Validation<'_> {
    pub(crate) fn suggestion(proposal: Digest) -> Self {
        Self {
            proposal: Some(proposal),
            ..Self::default()
        }
    }
}

pub(super) async fn check_expected(
    app: &App,
    revision: &Commit,
    id: &Digest,
    token: &Digest,
) -> WebResult<()> {
    if app
        .index
        .get(id, Some(revision))
        .await
        .map_err(index_error)?
        .1
        .is_some_and(|row| &row.record_token == token)
    {
        Ok(())
    } else {
        Err(WebError::conflict(
            "This mapping changed. Reopen it before adding it to your draft.",
        ))
    }
}

pub(crate) async fn validate(
    app: &App,
    text: &str,
    options: Validation<'_>,
) -> WebResult<DraftItem> {
    let Validation {
        original,
        expected,
        proposal,
    } = options;
    let record = parse_record(text)?;
    record.check_rationale().map_err(WebError::bad)?;
    let revision = app.require_revision().await?;
    if let Some(original) = original {
        check_expected(
            app,
            &revision,
            original,
            expected.ok_or_else(|| WebError::bad("Missing expected version."))?,
        )
        .await?;
    }
    let text = record.format_without_annotation(trakkin_mappings_corpus::DISCOVERED);
    let mut opposite =
        evaluate(&record, &mut EvaluationBudget::default()).map_err(WebError::bad)?;
    let db_url = app.database_url.clone();
    let key = record.assertion_id();
    let mut warnings = trakkin_mappings_source::registry::blocking(move || {
        with_observations(&db_url, |reader| {
            Ok(check(&record, reader)
                .into_iter()
                .map(|finding| format!("{}: {}", finding.reference, finding.message))
                .collect::<Vec<_>>())
        })
    })
    .await?
    .unwrap_or_else(|_| {
        vec!["Trakkin couldn't check this mapping against the latest source data.".into()]
    });
    opposite.operator.polarity = match opposite.operator.polarity {
        Polarity::Assert => Polarity::Reject,
        Polarity::Reject => Polarity::Assert,
    };
    let (reviewed, contradictions) = app
        .index
        .preview_context(
            &revision,
            std::slice::from_ref(&key),
            &[opposite.fingerprint()],
        )
        .await
        .map_err(index_error)?;
    if reviewed.contains_key(&key) && original != Some(&key) {
        return Err(WebError::conflict(
            "This mapping already exists. Open it to make changes.",
        ));
    }
    if !contradictions.is_empty() {
        warnings.push("A reviewed mapping says the opposite. Resolve the conflict in your draft before submitting.".into());
    }
    Ok(DraftItem {
        key,
        original: original.cloned(),
        expected: expected.cloned(),
        text: Some(text),
        findings: warnings,
        proposal,
    })
}

pub(super) async fn validate_edit(
    app: &App,
    context: &EditContext,
    text: &str,
) -> WebResult<DraftItem> {
    if let Some(suggestion) = &context.suggestion {
        review::current(app, suggestion).await?;
    }
    validate(
        app,
        text,
        Validation {
            original: context.original.as_ref(),
            expected: context.expected.as_ref(),
            proposal: context.suggestion.clone(),
        },
    )
    .await
}

pub(super) async fn check_edit(
    app: &App,
    context: &EditContext,
    text: &str,
    form: Option<&StatementForm>,
) -> WebResult<MappingCheck> {
    let failed = |message: String, location| MappingCheck {
        record: None,
        form: None,
        entries: BTreeMap::new(),
        diagnostics: vec![MappingDiagnostic::error(message, location)],
    };
    let text = match form.map(|form| apply_form(text, form, RECORD_LIMITS)) {
        Some(Ok(applied)) => applied,
        Some(Err(error)) => return Ok(failed(error.message, error.location)),
        None => text.to_owned(),
    };
    let record = match trakkin_mappings_language::parse_record(&text, RECORD_LIMITS) {
        Ok(record) => record,
        Err(diagnostic) => return Ok(failed(diagnostic.to_string(), None)),
    };
    let diagnostics = match evaluate(&record, &mut EvaluationBudget::default()) {
        Err(diagnostic) => {
            let location = record.locate(&diagnostic.span);
            let message = if location.is_some() {
                diagnostic.message
            } else {
                diagnostic.to_string()
            };
            vec![MappingDiagnostic::error(message, location)]
        }
        Ok(_) => match validate_edit(app, context, &text).await {
            Ok(item) => item
                .findings
                .into_iter()
                .map(MappingDiagnostic::warning)
                .collect(),
            Err(error) if error.status().is_client_error() => {
                vec![MappingDiagnostic::error(error.into_message(), None)]
            }
            Err(error) => return Err(error),
        },
    };
    let statement = record.statement();
    Ok(MappingCheck {
        record: Some(record.format_without_annotation(trakkin_mappings_corpus::DISCOVERED)),
        form: Some(StatementForm::from(statement)),
        entries: entries(app, statement.selections().map(|item| item.root.as_str())).await?,
        diagnostics,
    })
}

#[cfg(test)]
mod tests {
    use trakkin_mappings_language::Side;

    use trakkin_web::PublicUrl;

    use super::*;

    #[tokio::test]
    async fn checks_report_errors_under_the_selection_they_belong_to() {
        let pool = sqlx::PgPool::connect_lazy("postgres://localhost/unused").unwrap();
        let public_url = PublicUrl::parse("https://mappings.trakkin.dev/").unwrap();
        let app = App::new(pool, String::new(), public_url, None);
        let context = EditContext::default();
        let record = parse_record("a://work <=> b://work :: episode(episode=1..3)").unwrap();
        let mut form = StatementForm::from(record.statement());
        form.right.selections[0].weight = "0".into();
        let checked = check_edit(&app, &context, "", Some(&form)).await.unwrap();
        assert!(checked.record.is_none());
        assert_eq!(
            checked.diagnostics[0].location,
            Some(Location {
                side: Side::Right,
                index: 0
            })
        );
        assert_eq!(
            checked.diagnostics[0].message,
            "Weights must be positive whole numbers."
        );

        let checked = check_edit(&app, &context, "a://work <=>", None)
            .await
            .unwrap();
        assert!(checked.record.is_none());
        assert!(checked.diagnostics[0].location.is_none());
    }
}
