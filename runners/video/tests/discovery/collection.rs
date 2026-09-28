use std::fs;

use trakkin_mappings_corpus::{
    Corpus, DISCOVERED, Edit, Patch, PatchLimits,
    testing::{Repository, git},
};
use trakkin_mappings_source::{storage::rebuild_native, testing::Database};

use super::{initialize_collection, publish_catalogs, server::Server};
use crate::RUNNER;

#[test]
fn discovery_adds_local_edges_once_and_respects_rejections() {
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
    let commit = || {
        cli(&[
            "discovery",
            "commit",
            "--corpus",
            directory.to_str().unwrap(),
        ])
    };
    let execute = |sql: &'static str| runtime.block_on(sqlx::raw_sql(sql).execute(&pool)).unwrap();
    let applied = commit();
    assert_eq!(
        applied["commit"],
        git(directory, &["rev-parse", "HEAD"]).trim()
    );
    assert_eq!(applied["add"], 4);
    assert!(git(directory, &["status", "--porcelain"]).is_empty());
    let rerun = commit();
    assert_eq!(rerun["add"], 0);
    assert!(rerun["commit"].is_null());
    execute(
        "DELETE FROM ingestion.item WHERE source='co.anilist'; UPDATE ingestion.native_projection SET state='invalid' WHERE source='co.anilist'",
    );
    let invalid = commit();
    assert!(invalid["commit"].is_null(), "{invalid}");
    rebuild_native(url, "co.anilist").unwrap();
    assert!(commit()["commit"].is_null());
    let mut corpus = Corpus::local_inferred(fixture.git.clone(), "refs/heads/main").unwrap();
    let applied = corpus.refresh().unwrap();
    let (id, discovered) = applied
        .assertions(None, 10)
        .find(|(_, row)| {
            row.record
                .metadata()
                .annotation(DISCOVERED)
                .is_some_and(|annotation| {
                    annotation.to_string() == r#"#[discovered identifier "net.myanimelist"]"#
                })
        })
        .unwrap();
    let reject = format!(
        "# Separated by a curator\n{}\n",
        discovered
            .record
            .authored_statement()
            .replace(" <=> ", " !<=> ")
    );
    let patch = Patch {
        edits: vec![
            Edit::Remove {
                id: id.clone(),
                expected: discovered.record.revision().clone(),
            },
            Edit::Add { text: reject },
        ],
    };
    corpus
        .commit_local(
            &applied,
            &patch,
            PatchLimits::default(),
            "Curator rejection",
        )
        .unwrap();
    let rejected = commit();
    assert_eq!(rejected["add"], 0, "{rejected}");
    assert!(rejected["commit"].is_null());
    let revision = git(directory, &["rev-parse", "HEAD"]);
    let indexed = cli(&["corpus", "index", "--corpus", directory.to_str().unwrap()]);
    assert_eq!(indexed["revision"], revision.trim());
    let web = runtime.block_on(Server::start(url));
    runtime.block_on(web.check_search());
    drop(web);
    execute("UPDATE ingestion.projection_cursor SET rebuilding=TRUE");
    let refused = RUNNER
        .command()
        .args([
            "discovery",
            "commit",
            "--corpus",
            directory.to_str().unwrap(),
            "--database-url",
            url,
        ])
        .output()
        .unwrap();
    assert!(!refused.status.success());
    execute("UPDATE ingestion.projection_cursor SET rebuilding=FALSE");
    git(directory, &["reset", "--quiet", "--hard"]);
    let manifest = fs::read_to_string(directory.join("manifest.toml")).unwrap();
    fixture.write(
        "manifest.toml",
        manifest.replace(r#"classes = ["video"]"#, r#"classes = ["game"]"#),
    );
    fixture.commit();
    cli(&["corpus", "index", "--corpus", directory.to_str().unwrap()]);
    let external = commit();
    assert_eq!(external["items"], 0);
}
