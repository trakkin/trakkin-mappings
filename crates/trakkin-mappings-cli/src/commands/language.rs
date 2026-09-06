use std::{
    io::{self, Write},
    path::PathBuf,
};

use anyhow::{Result, ensure};
use clap::{Args, Subcommand};
use serde_json::json;
use trakkin_mappings_corpus::SHARD_LIMITS;
use trakkin_mappings_language::{
    EvaluationBudget, Limits, check_unique_assertions, contradicts, evaluate, evaluation_json,
    parse, parse_with_limits,
};

use super::io::{read, write_json};

#[derive(Args)]
pub struct Command {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    #[command(about = "Print a formatted mapping document to stdout")]
    Fmt {
        #[arg(default_value = "-")]
        input: PathBuf,
        #[arg(
            long,
            help = "Check formatting without printing the document. Fail if it would change"
        )]
        check: bool,
    },
    #[command(about = "Validate a mapping document")]
    Check {
        #[arg(default_value = "-")]
        input: PathBuf,
    },
    #[command(about = "Print the evaluated mappings as JSON")]
    Evaluate {
        #[arg(default_value = "-")]
        input: PathBuf,
    },
}

impl Command {
    pub fn run(self) -> Result<()> {
        let (input, include_meaning) = match self.action {
            Action::Fmt { input, check } => {
                let source = read(&input, SHARD_LIMITS.bytes)?;
                let formatted =
                    parse_with_limits(std::str::from_utf8(&source)?, SHARD_LIMITS)?.format();
                if check {
                    ensure!(
                        source == formatted.as_bytes(),
                        "{} requires formatting",
                        input.display()
                    );
                } else {
                    io::stdout().lock().write_all(formatted.as_bytes())?;
                }
                return Ok(());
            }
            Action::Check { input } => (input, false),
            Action::Evaluate { input } => (input, true),
        };
        let source = read(&input, Limits::default().bytes)?;
        let document = parse(std::str::from_utf8(&source)?)?;
        let records = document.records();
        check_unique_assertions(records)?;
        let mut budget = EvaluationBudget::bounded(1_000_000, 500_000);
        let mut evaluated = Vec::new();
        for record in records {
            let result = evaluate(record, &mut budget)?;
            for (other, meaning) in records.iter().zip(&evaluated) {
                ensure!(
                    !contradicts(meaning, &result),
                    "proved contradiction between {} and {}",
                    other.assertion_id(),
                    record.assertion_id()
                );
            }
            evaluated.push(result);
        }
        if include_meaning {
            let rows = records
                .iter()
                .zip(&evaluated)
                .map(|(record, result)| evaluation_json(record, result))
                .collect::<serde_json::Result<Vec<_>>>()?;
            return write_json(&json!({"assertions":rows}));
        }
        write_json(&json!({"assertion_count": records.len()}))
    }
}
