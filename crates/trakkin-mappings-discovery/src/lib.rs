mod align;
mod cache;
mod catalog;
mod challenges;
mod claim;
mod consistency;
mod evaluate;
mod extent;
mod history;
mod identifiers;
mod pairs;
mod patch;
pub mod proposals;
mod report;
mod rules;
mod run;
mod select;
mod semantics;
mod statement;
#[cfg(test)]
mod testing;
mod verify;
mod workset;

pub use align::{Alignment, Outcome};
pub use challenges::{Challenge, Resolution};
pub use evaluate::Evaluation;
pub use history::{RunSummary, history};
pub use pairs::RuleStats;
pub use patch::{Action, Change, Proof};
pub use report::{Accepted, Report, RuleCheck};
pub use rules::{
    ENGINE, Example, Expectation, Model, Rule, RuleSet, Score, Strategy, Tier,
    calibrate::{Calibration, Threshold},
    examples::{ExampleOutcome, Observed},
};
pub use run::{JobControl, Options, Progress, Sink, Stage, calibrate, check_rules, evaluate, run};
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
