use clap::Parser;
use trakkin_mappings_source::testing::fixture;

use crate::commands::Cli;

#[test]
fn sync_accepts_workers_for_all_sources_and_a_catalogue_for_one_source() {
    fixture::install();
    let parse = |args: &[&str]| {
        Cli::try_parse_from(
            ["trakkin-mappings", "source", "sync"]
                .into_iter()
                .chain(args.iter().copied()),
        )
    };
    assert!(parse(&[]).is_ok());
    assert!(parse(&["--workers", "2"]).is_ok());
    assert!(parse(&["example.left", "--catalogue", "item"]).is_ok());

    assert!(parse(&["--workers", "0"]).is_err());
    assert!(parse(&["example.left", "--workers", "2"]).is_err());
    assert!(parse(&["--catalogue", "item"]).is_err());
}
