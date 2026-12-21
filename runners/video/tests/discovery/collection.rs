use std::{fs, path::Path};

use serde_json::{Value, json};
use trakkin_mappings_cli::testing::success;
use trakkin_mappings_corpus::{
    Corpus, DISCOVERED, Edit, Patch, PatchLimits,
    testing::{Repository, git},
};
use trakkin_mappings_discovery::{
    Stage, Tier,
    proposals::{Filter, Store},
};
use trakkin_mappings_source::{
    storage::{
        Batch, Commit, PostgresStore, Update, catalog::Catalog, filters::Filters, index_native,
        rebuild_native,
    },
    testing::{Database, filter_query},
};

use super::{
    initialize_collection, proposals, publication::interrupt_publication, publish_catalogs, rules,
    server::ReviewServer,
};
use crate::RUNNER;

#[test]
fn discovery_writes_stable_local_edges_and_respects_rejections() {
    discovery(false);
}

#[test]
#[ignore = "measure discovery fanout and index rebuild costs on a disposable corpus"]
fn discovery_fanout_and_rebuild_costs() {
    discovery(true);
}

fn discovery(measure: bool) {
    trakkin_mappings_source::registry::install(RUNNER.sources);

    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    let directory = fixture.root();
    let base = initialize_collection(&fixture);
    publish_catalogs(url);
    let tmdb = "org.themoviedb";

    let runtime = super::runtime();
    let pool = runtime.block_on(async {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(url)
            .await
            .unwrap();
        trakkin_mappings_discovery::install(&pool).await.unwrap();
        pool
    });
    let cli = RUNNER.cli(url);
    let commit = || {
        cli(&[
            "discovery",
            "commit",
            "--corpus",
            directory.to_str().unwrap(),
        ])
    };
    proposals::verify(directory, url, &runtime, &pool, measure);
    if measure {
        return;
    }
    assert_eq!(git(directory, &["rev-parse", "main"]).trim(), base);
    let store = Store::new(pool.clone());
    let sources = [
        "co.anilist".into(),
        "net.myanimelist".into(),
        "com.thetvdb".into(),
        tmdb.into(),
    ];
    let initial_proposals = runtime
        .block_on(store.list(&base, Filter::default(), &sources, 10))
        .unwrap()
        .unwrap();
    assert_eq!(initial_proposals.len(), 8);
    assert!(initial_proposals.iter().all(|proposal| proposal.current));
    runtime.block_on(async {
        let mut fields = trakkin_mappings_discovery::proposals::fields(&sources, false);
        fields.extend(
            Catalog::new(pool.clone())
                .observed_fields()
                .await
                .unwrap()
                .metadata,
        );
        let expected = initial_proposals
            .iter()
            .filter(|p| [p.root.as_str(), p.counterpart.as_str()].contains(&"co.anilist://media/1"))
            .map(|p| &p.id)
            .collect::<Vec<_>>();
        assert!(!expected.is_empty());
        assert!(initial_proposals.iter().all(|p| p.tier == Tier::Commit));
        let scored = initial_proposals
            .iter()
            .filter(|p| p.confidence.is_some())
            .collect::<Vec<_>>();
        assert!(!scored.is_empty());
        let raw = filter_query(
            "all",
            &[("tier", "eq", &["commit"]), ("confidence", "ge", &["0"])],
        );
        let results = store
            .list(
                &base,
                Filter {
                    filters: Filters::parse(&raw, &fields).unwrap(),
                    ..Filter::default()
                },
                &sources,
                10,
            )
            .await
            .unwrap()
            .unwrap();
        assert!(
            results
                .iter()
                .map(|p| &p.id)
                .eq(scored.iter().map(|p| &p.id))
        );
        let raw = filter_query(
            "all",
            &[
                ("current", "eq", &["true"]),
                ("co.anilist.episode_duration_minutes", "bt", &["23", "25"]),
                ("co.anilist.status", "ni", &["CANCELLED"]),
            ],
        );
        let found = store
            .list(
                &base,
                Filter {
                    query: "First Run",
                    filters: Filters::parse(&raw, &fields).unwrap(),
                    ..Filter::default()
                },
                &sources,
                10,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.iter().map(|p| &p.id).collect::<Vec<_>>(), expected);

        let titles = async |after, limit| {
            store
                .list(
                    &base,
                    Filter {
                        query: "First Run",
                        after,
                        ..Filter::default()
                    },
                    &sources,
                    limit,
                )
                .await
                .unwrap()
                .unwrap()
        };
        let all = titles(None, 10).await;
        assert!(expected.iter().all(|id| all.iter().any(|p| &p.id == *id)));
        assert!(all.windows(2).all(|pair| pair[0].id < pair[1].id));
        let first = titles(None, 1).await;
        assert_eq!(first[0].id, all[0].id);
        let rest = titles(Some(&first[0].id), 10).await;
        assert!(
            rest.iter()
                .map(|p| &p.id)
                .eq(all[1..].iter().map(|p| &p.id))
        );
    });
    let execute = |sql: &'static str| runtime.block_on(sqlx::raw_sql(sql).execute(&pool)).unwrap();
    execute(
        "ALTER TABLE discovery.run ADD CONSTRAINT before_git CHECK(candidate IS NULL) NOT VALID",
    );
    let interrupted = |config: &Path| {
        let output = RUNNER
            .command()
            .current_dir(config)
            .env("TRAKKIN_MAPPINGS_RULES", "discovery")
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
        assert!(!output.status.success());
    };
    interrupted(rules());
    assert_eq!(git(directory, &["rev-parse", "HEAD"]).trim(), base);
    execute(
        "ALTER TABLE discovery.run DROP CONSTRAINT before_git, ADD CONSTRAINT after_git CHECK (finished_at IS NULL) NOT VALID",
    );
    interrupted(rules());
    let published = git(directory, &["rev-parse", "HEAD"]).trim().to_owned();
    assert_ne!(published, base);
    execute("ALTER TABLE discovery.run DROP CONSTRAINT after_git");
    let applied = commit();
    assert_eq!(applied["commit"], published);
    assert_eq!(
        applied["candidate_tree"],
        git(directory, &["rev-parse", "HEAD^{tree}"]).trim()
    );
    assert_eq!(
        applied["base_tree"],
        git(directory, &["rev-parse", "HEAD~^{tree}"]).trim()
    );
    assert_eq!(applied["add"], 8);
    assert!(git(directory, &["status", "--porcelain"]).is_empty());
    let trailers = git(directory, &["log", "-1", "--format=%(trailers:only)"]);
    for (key, field) in [("Run", "run"), ("Engine", "engine"), ("Rules", "ruleset")] {
        let value = applied[field].as_str().unwrap();
        assert!(
            trailers
                .lines()
                .any(|line| line == format!("Trakkin-Discovery-{key}: {value}"))
        );
    }
    let runs = cli(&["discovery", "runs", "--limit", "2"]);
    assert_eq!(runs.as_array().unwrap().len(), 2);
    assert_eq!(runs[0]["sink"], "commit");
    assert_eq!(runs[0]["commit"], applied["commit"]);
    assert_eq!(runs[1]["sink"], "commit");
    assert!(runs[1]["finished_at"].is_null());
    execute("ALTER TABLE discovery.run ADD CONSTRAINT no_op CHECK (finished_at IS NULL) NOT VALID");
    interrupted(rules());
    let interrupted_run = cli(&["discovery", "runs", "--limit", "1"])[0]["id"].clone();
    execute("ALTER TABLE discovery.run DROP CONSTRAINT no_op");
    let rerun = commit();
    assert_eq!(rerun["run"], interrupted_run);
    assert_eq!(rerun["candidate_tree"], applied["candidate_tree"]);
    assert_eq!(rerun["base_tree"], rerun["candidate_tree"]);
    assert_eq!(rerun["review_required"], false);
    assert_eq!(rerun["add"], 0);
    assert_eq!(rerun["replace"], 0);
    assert_eq!(rerun["withdraw"], 0);
    assert!(rerun["commit"].is_null());
    execute(
        "DELETE FROM ingestion.item WHERE source='co.anilist'; UPDATE ingestion.native_projection SET state='invalid' WHERE source='co.anilist'",
    );
    let invalid = commit();
    assert!(invalid["commit"].is_null(), "{invalid}");
    assert!(
        invalid["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["action"] == "defer" && change["proof"] == "invalid")
    );
    rebuild_native(url, "co.anilist").unwrap();
    assert!(commit()["commit"].is_null());
    let mut writer = PostgresStore::connect(url, tmdb, &["tv", "season"]).unwrap();
    writer.begin().unwrap();
    writer
        .capture(
            &json!({}),
            "pending-fixture",
            &[trakkin_mappings_source::WorkRequest {
                root: "tv:4".into(),
                descriptor: Default::default(),
            }],
        )
        .unwrap();
    writer.finish().unwrap();
    let pending = commit();
    assert_eq!(pending["withdraw"], 0);
    assert!(pending["commit"].is_null());
    assert!(
        pending["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["action"] == "defer" && change["proof"] == "pending"),
        "{pending}"
    );
    assert_eq!(pending["review_required"], false);
    assert!(pending["deferred"].as_u64().unwrap() > 0);
    execute("UPDATE ingestion.acquisitions SET pending=false WHERE root='tv:4'");
    assert_eq!(
        pending["verified"]["cached"],
        pending["verified"]["checked"]
    );
    let indexed = cli(&["corpus", "index", "--corpus", directory.to_str().unwrap()]);
    assert_eq!(indexed["revision"], applied["commit"]);
    let evaluation = cli(&["discovery", "evaluate"]);
    for source in ["net.myanimelist", "com.thetvdb", tmdb] {
        let works = &evaluation["works"][format!("co.anilist \u{2192} {source}")];
        assert_eq!(
            (&works["total"], &works["composed"]),
            (&json!(1), &json!(1)),
            "{source}"
        );
    }
    assert_eq!(evaluation["mappings"]["structure"], 4);
    let calibration = cli(&["discovery", "calibrate", "match"]);
    assert!(
        calibration["positives"].as_u64().unwrap() < 3,
        "{calibration}"
    );
    assert!(
        calibration["excluded_self_labels"]
            .as_u64()
            .unwrap_or_default()
            > 0
    );
    assert!(evaluation["identifier_recovery"].is_object());
    let reserved = tempfile::tempdir().unwrap();
    fs::create_dir(reserved.path().join("discovery")).unwrap();
    fs::copy(
        rules().join("discovery/rules.toml"),
        reserved.path().join("discovery/rules.toml"),
    )
    .unwrap();
    fs::write(
        reserved.path().join("discovery/audit.toml"),
        r#"[[audit]]
rule = "match"
mapping = "co.anilist://media/1 <=> net.myanimelist://anime/2"
verdict = "uncertain"
"#,
    )
    .unwrap();
    let withheld = success(
        RUNNER
            .command()
            .current_dir(reserved.path())
            .env("TRAKKIN_MAPPINGS_RULES", "discovery")
            .args(["discovery", "calibrate", "match", "--database-url", url])
            .output()
            .unwrap(),
    );
    assert_eq!(withheld["audit_uncertain"], 1);
    assert_eq!(withheld["withheld_candidates"], 3, "{withheld}");
    assert_eq!(withheld["positives"], 0);
    assert!(!invalid["coverage_alerts"].as_array().unwrap().is_empty());
    assert_eq!(cli(&["discovery", "propose"])["add"], 0);
    let empty = runtime
        .block_on(store.list(
            applied["commit"].as_str().unwrap(),
            Filter::default(),
            &sources,
            10,
        ))
        .unwrap()
        .unwrap();
    assert!(empty.is_empty());
    let mut corpus = Corpus::local_inferred(fixture.git.clone(), "refs/heads/main").unwrap();
    let applied = corpus.refresh().unwrap();
    let annotations: Vec<_> = applied
        .assertions(None, 10)
        .filter_map(|(_, row)| {
            row.record
                .metadata()
                .annotation(DISCOVERED)
                .map(|annotation| annotation.to_string())
        })
        .collect();
    assert!(
        annotations
            .iter()
            .any(|annotation| annotation == r#"#[discovered identifier "com.imdb"]"#),
        "{annotations:?}"
    );
    let (id, discovered) = applied
        .assertions(None, 10)
        .find(|(_, row)| {
            row.record
                .metadata()
                .annotation(DISCOVERED)
                .is_some_and(|annotation| {
                    annotation.to_string() == "#[discovered identifier idMal]"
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
    assert_eq!(
        (
            &rejected["add"],
            &rejected["withdraw"],
            &rejected["unavailable"]
        ),
        (&json!(0), &json!(0), &json!(0)),
        "{rejected}"
    );
    assert_eq!(
        rejected["accepted"]["identifier co.anilist \u{2194} net.myanimelist"]["count"],
        1
    );
    let rerun = commit();
    assert_eq!(rerun["add"], 0);
    assert!(rerun["commit"].is_null());

    let strict = tempfile::tempdir().unwrap();
    let config = fs::read_to_string(rules().join("discovery/rules.toml")).unwrap();
    fs::create_dir(strict.path().join("discovery")).unwrap();
    fs::write(
        strict.path().join("discovery/rules.toml"),
        config.replace("commit = 0.85", "commit = 1.0"),
    )
    .unwrap();
    let strict_run = |approval: Option<&str>| {
        let mut cmd = RUNNER.command();
        cmd.current_dir(strict.path())
            .env("TRAKKIN_MAPPINGS_RULES", "discovery")
            .args([
                "discovery",
                "commit",
                "--corpus",
                directory.to_str().unwrap(),
                "--database-url",
                url,
            ]);
        if let Some(id) = approval {
            cmd.args(["--approve", id]);
        }
        success(cmd.output().unwrap())
    };
    let strict_commit = || {
        let review = strict_run(None);
        if review["awaiting_review"] == true {
            strict_run(review["patch_digest"].as_str())
        } else {
            review
        }
    };
    let review = strict_run(None);
    assert_eq!(review["awaiting_review"], true);
    assert!(review["commit"].is_null());
    let approval = review["patch_digest"].as_str().unwrap();
    assert_eq!(
        strict_run(review["ruleset"].as_str())["awaiting_review"],
        true
    );
    let proposal_set = || proposals::versions(url);
    let mut recovered = Vec::new();
    for stage in [Stage::Publishing, Stage::Finalizing, Stage::Published] {
        let clone = tempfile::tempdir().unwrap();
        let path = clone.path();
        git(
            path,
            &["clone", "--no-local", directory.to_str().unwrap(), "."],
        );
        git(path, &["config", "user.name", "Discovery Test"]);
        git(path, &["config", "user.email", "test@example.invalid"]);
        let base = git(path, &["rev-parse", "HEAD"]);
        interrupt_publication(path, strict.path(), url, stage, approval);
        let head = git(path, &["rev-parse", "HEAD"]);
        assert_eq!(head == base, stage == Stage::Publishing);
        let latest = cli(&["discovery", "runs", "--limit", "1"]);
        assert_eq!(
            latest[0]["finished_at"].is_string(),
            stage == Stage::Published
        );
        for attempt in 0..2 {
            let replay = success(
                RUNNER
                    .command()
                    .current_dir(strict.path())
                    .env("TRAKKIN_MAPPINGS_RULES", "discovery")
                    .args([
                        "discovery",
                        "commit",
                        "--approve",
                        approval,
                        "--corpus",
                        path.to_str().unwrap(),
                        "--database-url",
                        url,
                    ])
                    .output()
                    .unwrap(),
            );
            if attempt == 0 && stage == Stage::Finalizing {
                assert_eq!(replay["run"], latest[0]["id"]);
            }
            if attempt == 1 || stage == Stage::Published {
                assert!(replay["commit"].is_null());
            }
        }
        let revision = git(path, &["rev-parse", "HEAD"]);
        let reports = runtime
            .block_on(
                sqlx::query_scalar::<_, sqlx::types::Json<Value>>(
                    r#"
SELECT report FROM discovery.run
WHERE finished_at IS NOT NULL AND report ->> 'commit' = $1
"#,
                )
                .bind(revision.trim())
                .fetch_all(&pool),
            )
            .unwrap();
        assert_eq!(reports.len(), 1);
        assert_eq!(git(path, &["rev-parse", "HEAD~"]), base);
        assert!(git(path, &["status", "--porcelain"]).is_empty());
        recovered.push((reports[0].0.clone(), proposal_set()));
    }
    let demoted = strict_commit();
    for (report, proposals) in recovered {
        for key in [
            "changes",
            "candidate_tree",
            "pins",
            "projections",
            "withdraw",
            "ruleset",
            "engine",
        ] {
            assert_eq!(report[key], demoted[key], "{key}");
        }
        assert_eq!(proposals, proposal_set());
    }
    let demotions = demoted["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|change| change["action"] == "demote")
        .collect::<Vec<_>>();
    assert!(!demotions.is_empty(), "{demoted}");
    assert_eq!(demoted["withdraw"], demotions.len());
    assert_eq!(demoted["review_required"], true);
    let revision = demoted["commit"].as_str().unwrap();
    let indexed = cli(&["corpus", "index", "--corpus", directory.to_str().unwrap()]);
    assert_eq!(indexed["revision"], revision);
    let suggestions = runtime
        .block_on(store.list(revision, Filter::default(), &sources, 100))
        .unwrap()
        .unwrap();
    let web = runtime.block_on(ReviewServer::start(url, &pool, false));
    runtime.block_on(web.check_login());
    runtime.block_on(web.check_filters());
    for demotion in demotions {
        assert!(demotion["previous"].is_string());
        let proposal = suggestions
            .iter()
            .find(|p| demotion["id"] == p.id.to_string())
            .expect("demoted proposal at the published candidate");
        assert!(proposal.current);
        let opened = runtime
            .block_on(store.list(
                revision,
                Filter {
                    versions: std::slice::from_ref(&proposal.version),
                    ..Filter::default()
                },
                &sources,
                1,
            ))
            .unwrap()
            .unwrap();
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0].version, proposal.version);
        runtime.block_on(web.open(revision, &proposal.version.to_string()));
    }
    drop(web);
    let assert_stale = || {
        let rows = runtime
            .block_on(store.list(revision, Filter::default(), &sources, 100))
            .unwrap()
            .unwrap();
        assert_eq!(rows.len(), suggestions.len());
        assert!(rows.iter().all(|proposal| !proposal.current));
    };
    let set_projection = |fingerprint: String| {
        runtime.block_on(async {
            sqlx::query(
                r#"
UPDATE ingestion.projection_cursor SET fingerprint = $1
WHERE source = 'co.anilist'
"#,
            )
            .bind(&fingerprint)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                r#"
UPDATE discovery.run
SET report = jsonb_set(report, '{projections,co.anilist}', to_jsonb($1::text))
WHERE report IS NOT NULL
"#,
            )
            .bind(fingerprint)
            .execute(&pool)
            .await
            .unwrap();
        });
    };
    let mut source = source_anilist::ANIME;
    let current = source.fingerprint();
    source.projection_revision += 1;
    set_projection(source.fingerprint());
    assert_stale();
    set_projection(current);
    execute("UPDATE ingestion.projection_cursor SET rebuilding=TRUE");
    interrupted(rules());
    assert_stale();
    execute("UPDATE ingestion.projection_cursor SET rebuilding=FALSE");
    let repeated = strict_commit();
    assert!(repeated["commit"].is_null(), "{repeated}");
    assert_eq!(repeated["withdraw"], 0);
    {
        let mut deletion = PostgresStore::connect(url, "com.thetvdb", &["movie"]).unwrap();
        deletion.begin().unwrap();
        deletion
            .commit(Commit {
                state: &json!({}),
                seen: &[],
                run_id: "retire",
                batch: &Batch {
                    updates: std::collections::BTreeMap::from([(
                        "movie:9".into(),
                        Update::deletion(&json!({"id":9}), json!({})).unwrap(),
                    )]),
                },
            })
            .unwrap();
        deletion.finish().unwrap();
        let newer = strict_commit();
        assert_eq!(newer["withdraw"], 0, "{newer}");
        assert!(
            newer["changes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["action"] == "defer" && c["proof"] == "newer"),
            "{newer}"
        );
        index_native(url, "com.thetvdb").unwrap();
        let retirement = strict_commit();
        assert_eq!(retirement["withdraw"], 1, "{retirement}");
        assert_eq!(
            git(directory, &["rev-parse", "HEAD"]).trim(),
            retirement["commit"]
        );
        assert!(
            retirement["changes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["action"] == "retire" && c["proof"] == "deleted")
        );
        let again = strict_commit();
        assert!(again["commit"].is_null());
    }
    let adopted = suggestions.iter().find(|p| p.rule == "match").unwrap();
    let curated = adopted
        .statement
        .lines()
        .filter(|line| !line.starts_with("#[discovered "))
        .collect::<Vec<_>>()
        .join("\n");
    let head = corpus.refresh().unwrap();
    corpus
        .commit_local(
            &head,
            &Patch {
                edits: vec![Edit::Add {
                    text: format!("# Validated by curator\n{curated}\n"),
                }],
            },
            PatchLimits::default(),
            "feat(corpus): adopt reviewed suggestion",
        )
        .unwrap();
    execute(
        "ALTER TABLE discovery.run ADD CONSTRAINT unfinished CHECK (finished_at IS NULL) NOT VALID",
    );
    interrupted(strict.path());
    let abandoned = cli(&["discovery", "runs", "--limit", "1"])[0]["id"].clone();
    execute("ALTER TABLE discovery.run DROP CONSTRAINT unfinished");
    git(
        directory,
        &[
            "commit",
            "--allow-empty",
            "-m",
            "test(corpus): move reviewer branch",
        ],
    );
    let after = strict_commit();
    assert_ne!(after["run"], abandoned);
    assert_eq!(after["base"], git(directory, &["rev-parse", "HEAD"]).trim());
    assert!(after["commit"].is_null());
    let retained = proposal_set();
    let again = strict_commit();
    assert_eq!(after["candidate_tree"], again["candidate_tree"]);
    assert_eq!(after["digest"], again["digest"]);
    assert_eq!(again["incremental"], true);
    assert_eq!(again["items"], 0);
    assert_eq!(again["changes"], json!([]));
    assert_eq!(retained, proposal_set());
    assert!(
        !after["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == adopted.id.to_string() && c["action"] != "protect")
    );
    let curated = corpus.refresh().unwrap();
    let record = curated.get(&adopted.id).unwrap();
    assert!(record.text.contains("Validated by curator"));
    assert!(record.record.metadata().annotation(DISCOVERED).is_none());
    git(directory, &["reset", "--quiet", "--hard"]);
    let manifest = fs::read_to_string(directory.join("manifest.toml")).unwrap();
    let scoped = |classes: &str| {
        fixture.write(
            "manifest.toml",
            manifest.replace(r#"classes = ["video", "print"]"#, classes),
        );
        fixture.commit();
        cli(&["corpus", "index", "--corpus", directory.to_str().unwrap()]);
    };
    scoped(r#"classes = ["print"]"#);
    let printed = cli(&["discovery", "evaluate"]);
    assert_eq!(printed["works"], json!({}), "{printed}");
    let proposed = cli(&["discovery", "propose"]);
    assert!(
        proposed["accepted"]
            .as_object()
            .unwrap()
            .values()
            .all(|accepted| accepted["count"] == 0),
        "{proposed}"
    );
    scoped(r#"classes = ["game"]"#);
    let external = cli(&["discovery", "propose"]);
    assert_eq!(external["items"], 0);
}
