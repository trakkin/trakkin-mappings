use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

use serde_json::Value;
use trakkin_mappings_language::parse;

fn run(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_trakkin-mappings"))
        .args(args)
        .env_remove("TRAKKIN_MAPPINGS_DATABASE_URL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn success(output: Output) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn standalone_cli_does_not_advertise_or_silently_skip_source_operations() {
    let help = String::from_utf8(success(run(&["--help"], ""))).unwrap();
    for name in ["language", "corpus", "serve", "healthcheck"] {
        assert!(help.contains(name));
    }
    assert!(!help.contains("  source "));
    assert!(!help.contains("  maintenance "));
    for args in [
        &["source", "sync"][..],
        &["maintenance", "run"],
        &["source", "index"],
        &["language", "check", "--sources"],
        &[
            "discovery",
            "verify",
            "--database-url",
            "postgres://invalid",
        ],
    ] {
        let result = run(args, "");
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("requires a runner"),
            "{args:?}"
        );
    }
}

#[test]
fn formats_checks_and_evaluates_without_a_database() {
    let unformatted = "[b://1,b://2]  =>  a://3 @2\n";
    let formatted = success(run(&["language", "fmt"], unformatted));
    assert_eq!(formatted, b"[b://1, b://2] => a://3 @2\n");
    assert!(
        !run(&["language", "fmt", "--check"], unformatted)
            .status
            .success()
    );
    let formatted = std::str::from_utf8(&formatted).unwrap();
    success(run(&["language", "fmt", "--check"], formatted));
    let json: Value =
        serde_json::from_slice(&success(run(&["language", "evaluate"], formatted))).unwrap();
    let parsed = parse(unformatted).unwrap();
    let record = &parsed.records()[0];
    assert_eq!(
        json["assertions"][0]["id"],
        record.assertion_id().to_string()
    );
    assert_eq!(json["assertions"][0]["meaning"][2], "positional");
    let conflicting = "a://a => b://b\n\n# Reviewed mismatch\na://a !=> b://b\n";
    let output = run(&["language", "check"], conflicting);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("proved contradiction"));
}

#[test]
fn open_ranges_evaluate_offline_and_retired_directives_are_rejected() {
    let source = "a://a :: episode(order=printed, season=2, episode=0..) <=> b://b :: episode(episode=1..)\n";
    let evaluated: Value =
        serde_json::from_slice(&success(run(&["language", "evaluate"], source))).unwrap();
    assert!(evaluated["assertions"][0]["meaning"][3][0][2].is_null());
    let malformed = format!("{source}\nexample://incomplete <=>");
    assert!(!run(&["language", "check"], &malformed).status.success());
}
