use std::fs;

use serde_json::json;
use trakkin_mappings_corpus::testing::{Repository, git};
use trakkin_mappings_source::{storage::rebuild_native, testing::Database};

use super::{initialize_collection, publish_catalogs, server::Server};
use crate::RUNNER;

#[test]
fn discovery_reports_entries_that_share_identifiers_or_titles_and_dates() {
    trakkin_mappings_source::registry::install(RUNNER.sources);

    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    let directory = fixture.root();
    initialize_collection(&fixture);
    publish_catalogs(url);

    let runtime = super::runtime();
    let pool = runtime.block_on(sqlx::PgPool::connect(url)).unwrap();
    let cli = RUNNER.cli(url);
    let corpus = directory.to_str().unwrap();
    let candidates = || cli(&["discovery", "candidates", "--corpus", corpus]);
    let execute = |sql: &'static str| runtime.block_on(sqlx::raw_sql(sql).execute(&pool)).unwrap();
    let report = candidates();
    assert_eq!(
        report["base"],
        git(directory, &["rev-parse", "HEAD"]).trim()
    );
    assert_eq!(report["items"], 4);
    for (rule, left, right, fields) in [
        (
            "identifier",
            "co.anilist://media/1",
            "net.anidb://anime/2",
            json!(["net.myanimelist"]),
        ),
        (
            "match",
            "co.anilist://media/3",
            "net.anidb://anime/9",
            json!(["title", "first_release"]),
        ),
    ] {
        assert_eq!(
            report["candidates"][format!("{rule} co.anilist \u{2194} net.anidb")],
            json!({
                "count": 1,
                "samples": [{"left": left, "right": right, "fields": fields, "tier": "commit"}],
            })
        );
    }
    execute(
        "DELETE FROM ingestion.item WHERE source='co.anilist'; UPDATE ingestion.native_projection SET state='invalid' WHERE source='co.anilist'",
    );
    assert_eq!(candidates()["candidates"], json!({}));
    rebuild_native(url, "co.anilist").unwrap();
    assert_eq!(candidates()["candidates"], report["candidates"]);

    let indexed = cli(&["corpus", "index", "--corpus", corpus]);
    assert_eq!(indexed["revision"], report["base"]);
    let web = runtime.block_on(Server::start(url));
    runtime.block_on(web.check_search());
    drop(web);
    execute("UPDATE ingestion.projection_cursor SET rebuilding=TRUE");
    let refused = RUNNER
        .command()
        .args(["discovery", "candidates", "--corpus", corpus])
        .args(["--database-url", url])
        .output()
        .unwrap();
    assert!(!refused.status.success());
    execute("UPDATE ingestion.projection_cursor SET rebuilding=FALSE");
    let manifest = fs::read_to_string(directory.join("manifest.toml")).unwrap();
    fixture.write(
        "manifest.toml",
        manifest.replace(r#"classes = ["video"]"#, r#"classes = ["game"]"#),
    );
    fixture.commit();
    assert_eq!(candidates()["items"], 0);
}
