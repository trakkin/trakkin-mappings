use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, Serialize};
use trakkin_mappings_maintenance::{Job, Origin, Overview, Queue};
use trakkin_mappings_source::registry::{definition, registered};
use utoipa::ToSchema;

use crate::{
    auth::{self, Permission},
    response::{WebError, WebResult},
    state::WebState,
};

#[derive(Clone, Copy)]
pub struct Maintenance {
    pub corpus: bool,
    pub discovery: bool,
    pub auto_publish: bool,
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct JobsQuery {
    #[serde(default)]
    #[param(required = false)]
    page: u32,
    job: Option<Job>,
}

#[derive(Serialize, ToSchema)]
pub(crate) struct Jobs {
    sources: Vec<&'static str>,
    corpus: bool,
    discovery: bool,
    auto_publish: bool,
    overview: Overview,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewJob {
    csrf: String,
    job: Job,
    source: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub(crate) struct AcceptedJob {
    id: i64,
}

#[utoipa::path(
    get, path = "/api/admin/jobs",
    operation_id = "getJobs",
    summary = "List maintenance schedules, active jobs and recent attempts",
    params(JobsQuery),
    responses(
        (status = 200, description = "Maintenance jobs", body = Jobs),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn jobs(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<JobsQuery>,
) -> WebResult<Json<Jobs>> {
    auth::authorized(&app, &headers, Permission::Administer).await?;
    let config = app.maintenance.ok_or_else(unavailable)?;
    let indexed = app.indexed().await?.is_some();
    Ok(Json(Jobs {
        sources: registered().iter().map(|source| source.namespace).collect(),
        corpus: config.corpus || indexed,
        discovery: config.discovery && indexed,
        auto_publish: config.auto_publish,
        overview: Queue::new(app.pool.clone())
            .overview(query.page, query.job)
            .await?,
    }))
}

#[utoipa::path(
    post, path = "/api/admin/jobs",
    operation_id = "submitJob",
    summary = "Queue a maintenance job",
    request_body = NewJob,
    responses(
        (status = 202, description = "Job queued", body = AcceptedJob),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn submit(
    State(app): State<WebState>,
    headers: HeaderMap,
    Json(NewJob { csrf, job, source }): Json<NewJob>,
) -> WebResult<(StatusCode, Json<AcceptedJob>)> {
    let account = auth::authorized(&app, &headers, Permission::Administer).await?;
    let config = app.maintenance.ok_or_else(unavailable)?;
    auth::check_csrf(&account, &csrf)?;
    if source
        .as_ref()
        .is_some_and(|name| !job.accepts_source() || definition(name).is_none())
    {
        return Err(WebError::bad("Select an installed source for this job."));
    }
    if job != Job::Corpus && registered().is_empty() {
        return Err(WebError::bad("No catalog sources are installed."));
    }
    if job == Job::Discovery && !config.discovery {
        return Err(WebError::bad("Configure trusted discovery rules first."));
    }
    if (job == Job::Discovery || (job == Job::Corpus && !config.corpus))
        && app.indexed().await?.is_none()
    {
        return Err(WebError::bad("Configure and index a corpus first."));
    }
    let id = Queue::new(app.pool.clone())
        .submit(job, source.as_deref(), Origin::Admin)
        .await?
        .ok_or_else(|| WebError::conflict("This job is already queued or running."))?;
    Ok((StatusCode::ACCEPTED, Json(AcceptedJob { id })))
}

fn unavailable() -> WebError {
    WebError::unavailable("Maintenance is unavailable on this server.")
}
