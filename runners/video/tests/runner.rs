mod discovery;

use trakkin_mappings_cli::testing::Runner;
use trakkin_mappings_source::testing::Database;

const RUNNER: Runner = Runner {
    directory: env!("CARGO_MANIFEST_DIR"),
    binary: env!("CARGO_BIN_EXE_trakkin-mappings-video"),
    sources: &trakkin_mappings_video::SOURCES,
};

#[test]
fn every_source_conforms_and_round_trips_through_the_item_tables() {
    trakkin_mappings_source::testing::conformance(RUNNER.sources);
}

#[test]
fn status_and_show_read_live_and_deleted_records_without_credentials() {
    RUNNER.check_reads();
}

#[test]
fn sync_reports_failures_in_source_order_when_coordination_is_unavailable() {
    RUNNER.check_coordination();
}

#[test]
fn invalid_domains_and_keys_fail_before_connecting() {
    for (source, invalid) in [
        ("net.anidb", "episode"),
        ("co.anilist", "episode"),
        ("net.myanimelist", "episodes"),
        ("org.themoviedb", "season"),
        ("com.thetvdb", "episode"),
    ] {
        let output = RUNNER
            .source()
            .args(["sync", source, "--catalogue", invalid])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("Unsupported catalogue"));
    }
    for key in ["123", "episode:", "media:123"] {
        let output = RUNNER
            .source()
            .args(["show", "org.themoviedb", key])
            .output()
            .unwrap();
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("qualified native key") || error.contains("Unsupported domain"),
            "{error}"
        );
    }
}

#[test]
fn myanimelist_requires_a_server_key_to_sync_anime() {
    let database = Database::start();
    let output = RUNNER
        .source()
        .env("TRAKKIN_MAPPINGS_DATABASE_URL", database.url.as_str())
        .args(["sync", "net.myanimelist", "--catalogue", "anime"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("TRAKKIN_MAPPINGS_SOURCE_TENRAI_SERVER_KEY")
    );
}
