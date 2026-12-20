use std::{
    fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

use serde_json::json;
use trakkin_mappings_corpus::{
    Corpus, GitRepository,
    testing::{Repository, git},
};
use trakkin_mappings_discovery::{Action, JobControl, Options, Report, RuleSet, Sink, Stage, run};
use trakkin_mappings_language::parse_record;
use trakkin_mappings_source::{
    storage::{Batch, Commit, PostgresStore, Update, index_native},
    testing::{Database, publish_source},
};

use super::{initialize_collection, publish_catalogs, rules};
use crate::RUNNER;

#[test]
#[ignore = "subprocess of discovery_writes_stable_local_edges_and_respects_rejections"]
fn publication_boundary() {
    let path = std::env::current_dir().unwrap();
    let url = std::env::var("DISPOSABLE_DATABASE").unwrap();
    let pause = std::env::var("PUBLICATION_STAGE").unwrap();
    let options = Options {
        job: None,
        resolutions: Default::default(),
        approval: std::env::var("PUBLICATION_APPROVAL")
            .ok()
            .map(|id| id.parse().unwrap()),
        rules: RuleSet::load(
            &Path::new(&std::env::var_os("PUBLICATION_RULES").unwrap()).join("discovery"),
        )
        .unwrap()
        .into(),
        connections: 1.try_into().unwrap(),
    };
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let mut corpus =
        Corpus::local_inferred(GitRepository::open(&path).unwrap(), "refs/heads/main").unwrap();
    let snapshot = corpus.refresh().unwrap();
    super::runtime().block_on(async {
        let pool = sqlx::PgPool::connect(&url).await.unwrap();
        run(
            &pool,
            &url,
            snapshot,
            Sink::Commit(&corpus),
            &options,
            move |progress| {
                if progress.stage.to_string() == pause {
                    fs::write(path.join(".git/paused"), &pause).unwrap();
                    std::thread::sleep(Duration::from_secs(30));
                    panic!("parent did not terminate the worker");
                }
            },
        )
        .await
        .unwrap();
    });
}

pub(super) fn interrupt_publication(
    directory: &Path,
    config: &Path,
    database: &str,
    stage: Stage,
    approval: &str,
) {
    let mut worker = Command::new(std::env::current_exe().unwrap())
        .current_dir(directory)
        .env("DISPOSABLE_DATABASE", database)
        .env("PUBLICATION_RULES", config)
        .env("PUBLICATION_APPROVAL", approval)
        .env("PUBLICATION_STAGE", stage.to_string())
        .args([
            "--ignored",
            "--exact",
            "discovery::publication::publication_boundary",
            "--nocapture",
        ])
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !directory.join(".git/paused").exists() {
        assert!(
            worker.try_wait().unwrap().is_none(),
            "worker exited before {stage}"
        );
        if Instant::now() >= deadline {
            worker.kill().unwrap();
            worker.wait().unwrap();
            panic!("worker did not reach {stage}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    worker.kill().unwrap();
    assert!(!worker.wait().unwrap().success());
}

fn publish_matching_seasons(url: &str) {
    let tvdb = (1..=12)
        .map(|n| json!({"id":100+n,"seasonNumber":1,"number":n}))
        .collect::<Vec<_>>();
    let tmdb = (1..=12)
        .map(|n| json!({"id":200+n,"season_number":1,"episode_number":n}))
        .collect::<Vec<_>>();
    publish_source(
        url,
        "com.thetvdb",
        &["series", "episode"],
        &[
            (
                "series:1",
                json!({
                    "series": {
                        "id": 1,
                        "seasonTypes": [{"id": 1, "type": "official"}],
                        "remoteIds": [{"sourceName": "TMDB", "id": "2"}]
                    },
                    "episode_orders": {"official": tvdb},
                    "episode_order_complete": {"official": true}
                }),
                json!({}),
            ),
            ("episode:107", tvdb[6].clone(), json!({"parent":"series:1"})),
        ],
    );
    publish_source(
        url,
        "org.themoviedb",
        &["tv", "season", "episode"],
        &[
            (
                "tv:2",
                json!({"id":2,"seasons":[{"id":3,"season_number":1,"episode_count":12}]}),
                json!({}),
            ),
            (
                "season:3",
                json!({"id":3,"season_number":1,"episodes":tmdb}),
                json!({"parent":"tv:2"}),
            ),
            ("episode:207", tmdb[6].clone(), json!({"parent":"season:3"})),
            ("episode:208", tmdb[7].clone(), json!({"parent":"season:3"})),
        ],
    );
}

#[test]
fn automatic_publication_settles_staged_suggestions_only_after_push() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    let path = fixture.root();
    let base = initialize_collection(&fixture);
    publish_catalogs(url);
    let options = Options {
        job: None,
        rules: RuleSet::load(&rules().join("discovery")).unwrap().into(),
        approval: None,
        resolutions: Default::default(),
        connections: 1.try_into().unwrap(),
    };
    let mut corpus = Corpus::local_inferred(fixture.git.clone(), "refs/heads/main").unwrap();
    let snapshot = corpus.refresh().unwrap();
    let runtime = super::runtime();
    let pool = runtime.block_on(sqlx::PgPool::connect(url)).unwrap();
    let discover =
        |sink| runtime.block_on(run(&pool, url, snapshot.clone(), sink, &options, |_| {}));
    let staged = discover(Sink::Propose).unwrap();
    let queued = || {
        runtime
            .block_on(
                sqlx::query_scalar::<_, i64>("SELECT count(*) FROM discovery.proposal")
                    .fetch_one(&pool),
            )
            .unwrap()
    };
    assert_eq!(staged.add, 8);
    assert_eq!(queued(), 8);

    let control = JobControl {
        cancel: Default::default(),
        begin_finalization: std::sync::Arc::new(|_| panic!("cancelled job reached finalization")),
    };
    let cancel = control.cancel.clone();
    let cancelled = runtime.block_on(run(
        &pool,
        url,
        snapshot.clone(),
        Sink::Publish(&corpus, &|_, _| panic!("cancelled job pushed changes")),
        &Options {
            job: Some(control),
            ..options.clone()
        },
        move |step| {
            if step.stage == Stage::Verifying {
                cancel.cancel();
            }
        },
    ));
    assert_eq!(cancelled.err().unwrap().to_string(), "Job cancelled");
    assert_eq!(git(path, &["rev-parse", "main"]).trim(), base);
    assert_eq!(queued(), 8);

    let rejected = discover(Sink::Publish(&corpus, &|_, _| {
        Box::pin(async { Err(std::io::Error::other("rejected push").into()) })
    }));
    assert_eq!(rejected.err().unwrap().to_string(), "rejected push");
    assert_eq!(queued(), 8);
    git(path, &["update-ref", "refs/heads/main", &base]);
    let pushed = discover(Sink::Publish(&corpus, &|from, to| {
        assert_eq!(from.as_str(), base);
        assert_eq!(to.as_str(), git(path, &["rev-parse", "main"]).trim());
        Box::pin(async { Ok(()) })
    }))
    .unwrap();
    assert_eq!(pushed.add, 8);
    assert!(pushed.commit.is_some());
    assert_eq!(queued(), 0);
}

#[test]
fn a_curated_episode_rejection_blocks_automatic_publication_of_a_new_range() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    publish_matching_seasons(url);
    let fixture = Repository::init();
    let directory = fixture.root();
    fixture.write(
        "manifest.toml",
        r#"version = 1
instance = "fixture"
licenses = ["CC0-1.0"]
classes = ["video"]
[namespaces]
"com.thetvdb" = {}
"org.themoviedb" = {}
"#,
    );
    let cli = RUNNER.cli(url);
    let discover = |id| {
        fixture.write(
            "mappings/com.thetvdb+org.themoviedb/ab/c.trk",
            format!(
                "# Different cuts\ncom.thetvdb://episode/107 !<=> org.themoviedb://episode/{id}\n"
            ),
        );
        let base = fixture.commit().to_string();
        let report = cli(&[
            "discovery",
            "commit",
            "--corpus",
            directory.to_str().unwrap(),
        ]);
        (base, serde_json::from_value::<Report>(report).unwrap())
    };
    let assert_add = |report: &Report, text: &str| {
        let id = parse_record(text, Default::default())
            .unwrap()
            .assertion_id();
        assert!(
            report
                .changes
                .iter()
                .any(|change| change.action == Action::Add && change.id == id),
            "missing addition: {text}"
        );
        id
    };
    let range = "com.thetvdb://series/1 :: episode(order=official, season=1, episode=1..12)
        <=> org.themoviedb://tv/2 :: episode(season=1, episode=1..12)";
    let (base, blocked) = discover(207);
    let range_id = assert_add(&blocked, range);
    assert_add(
        &blocked,
        "com.thetvdb://episode/107
        <=> com.thetvdb://series/1 :: episode(order=official, season=1, episode=7)",
    );
    assert_add(
        &blocked,
        "org.themoviedb://episode/207
        <=> org.themoviedb://tv/2 :: episode(season=1, episode=7)",
    );
    assert_eq!(blocked.verified.address_conflicts, [range_id].into());
    assert!(blocked.review_required && blocked.awaiting_review);
    assert!(blocked.commit.is_none());
    assert_eq!(git(directory, &["rev-parse", "main"]).trim(), base);

    let (_, allowed) = discover(208);
    assert!(allowed.verified.address_conflicts.is_empty());
    assert_add(&allowed, range);
    assert_eq!(
        allowed.commit.unwrap(),
        git(directory, &["rev-parse", "main"]).trim()
    );
}

#[test]
fn publication_continues_past_uncertain_entries_but_holds_mass_withdrawals() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    let directory = fixture.root();
    initialize_collection(&fixture);
    publish_source(url, "net.myanimelist", &["anime"], &[]);
    let movies = |source, movie: fn(u32) -> serde_json::Value| {
        for id in 1..=8 {
            let key = format!("movie:{id}");
            publish_source(url, source, &["movie"], &[(&key, movie(id), json!({}))]);
        }
    };
    movies(
        "org.themoviedb",
        |id| json!({"id": id, "title": "Film", "imdb_id": format!("tt{id:07}")}),
    );
    movies("com.thetvdb", |id| {
        json!({
            "id": id,
            "name": "Movie",
            "remoteIds": [{"sourceName": "IMDB", "id": format!("tt{id:07}")}]
        })
    });
    for (id, title, episodes, complete) in [
        (1, "ファースト・ラン", json!(null), true),
        (2, "遠い海岸の物語", json!(30), false),
    ] {
        publish_source(
            url,
            "co.anilist",
            &["media"],
            &[(
                &format!("media:{id}"),
                json!({
                    "id": id,
                    "type": "ANIME",
                    "status": "FINISHED",
                    "episodes": episodes,
                    "title": {"native": title},
                    "startDate": {"year": 2025, "month": 1, "day": 1}
                }),
                json!({}),
            )],
        );
        publish_source(
            url,
            "com.thetvdb",
            &["series"],
            &[(
                &format!("series:{id}"),
                json!({
                    "series": {
                        "id": id,
                        "name": title,
                        "firstAired": "2025-01-01",
                        "seasonTypes": [{"id": 1, "type": "official"}]
                    },
                    "episode_orders": {
                        "official": [{"id": id, "seasonNumber": 1, "number": 1}]
                    },
                    "episode_order_complete": {"official": complete}
                }),
                json!({}),
            )],
        );
    }
    let cli = RUNNER.cli(url);
    let discover = || {
        let report = cli(&[
            "discovery",
            "commit",
            "--corpus",
            directory.to_str().unwrap(),
        ]);
        serde_json::from_value::<Report>(report).unwrap()
    };
    let delete = |ids: std::ops::RangeInclusive<u32>| {
        let mut store = PostgresStore::connect(url, "com.thetvdb", &["movie"]).unwrap();
        store.begin().unwrap();
        store
            .commit(Commit {
                state: &json!({}),
                seen: &[],
                run_id: "deletion",
                batch: &Batch {
                    updates: ids
                        .map(|id| {
                            let update = Update::deletion(&json!({"id": id}), json!({})).unwrap();
                            (format!("movie:{id}"), update)
                        })
                        .collect(),
                },
            })
            .unwrap();
        store.finish().unwrap();
        index_native(url, "com.thetvdb").unwrap();
    };

    let first = discover();
    assert_eq!(first.unavailable, 1);
    assert!(first.commit.is_some());

    delete(1..=1);
    let routine = discover();
    assert_eq!(routine.withdraw, 1);
    assert!(routine.commit.is_some());

    fixture.write("mappings/a+b/ab/d.trk", "a://two => b://two\n");
    fixture.commit();
    delete(2..=8);
    let held = discover();
    assert_eq!(held.withdraw, 7);
    assert!(held.mass_withdrawal && !held.coverage_alerts.is_empty());
    assert!(held.awaiting_review && held.commit.is_none());
}
