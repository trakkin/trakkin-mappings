mod queue;
mod schedule;
#[cfg(test)]
mod tests;

pub use queue::{Lease, Queue, Worker};
pub use schedule::Schedule;

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use utoipa::ToSchema;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Job {
    Sync,
    Index,
    Corpus,
    Discovery,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Status {
    Queued,
    Running,
    Finalizing,
    Cancelling,
    Cancelled,
    Succeeded,
    Failed,
}

#[derive(Clone, Copy, Debug, Serialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Origin {
    Admin,
    Cli,
    Schedule,
    Startup,
}

#[derive(Debug, FromRow, Serialize, ToSchema)]
pub struct Run {
    pub id: i64,
    pub job: Job,
    pub source: Option<String>,
    pub origin: Origin,
    pub status: Status,
    pub queued_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub progress: Option<String>,
}

#[derive(FromRow, Serialize, ToSchema)]
pub struct Timing {
    pub job: Job,
    pub expression: Option<String>,
    pub next_run: Option<String>,
    pub last_success: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct Overview {
    pub active: Vec<Run>,
    pub recent: Vec<Run>,
    pub has_more: bool,
    pub timings: Vec<Timing>,
}

impl Job {
    pub fn accepts_source(self) -> bool {
        matches!(self, Self::Sync | Self::Index)
    }
}

pub async fn install(pool: &PgPool) -> anyhow::Result<()> {
    sqlx::migrate!().run(pool).await?;
    Ok(())
}
