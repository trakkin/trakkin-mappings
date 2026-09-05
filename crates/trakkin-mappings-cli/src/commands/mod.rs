mod io;
mod language;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version, about = "Manage Trakkin mappings")]
struct Cli {
    #[command(subcommand)]
    command: Operation,
}

#[derive(Subcommand)]
enum Operation {
    #[command(about = "Format and check mapping documents")]
    Language(language::Command),
}

pub(super) fn run() -> Result<()> {
    match Cli::parse().command {
        Operation::Language(command) => command.run(),
    }
}
