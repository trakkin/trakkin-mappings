mod anchors;
mod audit;
mod candidates;
mod catalog;
mod compare;
mod contributions;
mod discover;
mod evidence;
mod history;
mod lists;
mod mappings;
mod nodes;
mod patch;
mod place;
mod preview;
pub mod proposals;
mod report;
mod run;
mod statement;
mod verify;

pub use audit::{Audit, Score};
pub use history::{RunSummary, history};
pub use patch::Changes;
pub use preview::{Audited, Preview, Sample, preview};
pub use report::{Report, Size};
pub use run::{JobControl, Options, Progress, Sink, run};
pub use statement::evidence;
pub use verify::{Verification, verify};

use anyhow::Result;
use sqlx::PgPool;

pub async fn install(pool: &PgPool) -> Result<()> {
    sqlx::query("CREATE SCHEMA IF NOT EXISTS discovery")
        .execute(pool)
        .await?;
    sqlx::migrate!("./migrations").run(pool).await?;
    Ok(())
}
