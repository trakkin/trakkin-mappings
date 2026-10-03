mod align;
mod catalog;
mod claim;
mod extent;
mod pairs;
mod patch;
mod report;
mod rules;
mod run;
mod select;
mod semantics;
mod statement;
#[cfg(test)]
mod testing;
mod verify;

pub use align::{Alignment, Outcome};
pub use pairs::RuleStats;
pub use patch::{Action, Change, Proof};
pub use report::{Accepted, Report, RuleCheck};
pub use rules::{
    ENGINE, Example, Expectation, Model, Rule, RuleSet, Score, Strategy, Tier,
    examples::{ExampleOutcome, Observed},
};
pub use run::{Options, Progress, Stage, check_rules, run};
pub use verify::{Verification, verify};
