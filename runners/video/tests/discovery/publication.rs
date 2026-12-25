use std::{
    fs,
    ops::RangeInclusive,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use trakkin_mappings_corpus::{
    Corpus, GitRepository,
    testing::{Repository, git},
};
use trakkin_mappings_discovery::{JobControl, Options, Progress, Report, Sink, run};
use trakkin_mappings_source::{
    storage::{Batch, Commit, PostgresStore, Update, index_native},
    testing::{Database, publish_source},
};

use super::{initialize_collection, publish_catalogs};
use crate::RUNNER;

const SHOWS: &str = "mappings/com.thetvdb+org.themoviedb/ab/c.trk";

fn options() -> Options {
    Options {
        approval: None,
        connections: 1.try_into().unwrap(),
        job: None,
    }
}

/// Runs discovery and gives the report and the mappings that are published afterwards.
fn commit(url: &str, fixture: &Repository, approve: &[&str]) -> (Report, Vec<String>) {
    let corpus = fixture.root().to_str().unwrap();
    let arguments = [&["discovery", "commit", "--corpus", corpus], approve].concat();
    let report = serde_json::from_value(RUNNER.cli(url)(&arguments)).unwrap();
    let mut corpus = Corpus::local_inferred(fixture.git.clone(), "refs/heads/main").unwrap();
    let snapshot = corpus.refresh().unwrap();
    let mappings = snapshot
        .assertions(None, usize::MAX)
        .map(|(_, assertion)| assertion.record.canonical_statement())
        .collect();
    (report, mappings)
}

/// A season of twelve weekly episodes on both services, and which numbers they have.
fn publish_season(url: &str, tvdb: RangeInclusive<u32>, tmdb: RangeInclusive<u32>) {
    let day = |week: usize| format!("2025-{:02}-{:02}", 1 + week / 4, 1 + week % 4 * 7);
    let ours = tvdb
        .enumerate()
        .map(|(week, number)| {
            json!({"id": 100 + week, "seasonNumber": 1, "number": number, "aired": day(week)})
        })
        .collect::<Vec<_>>();
    let theirs = tmdb
        .enumerate()
        .map(|(week, number)| {
            json!({
                "id": 200 + week, "season_number": 1, "episode_number": number,
                "air_date": day(week)
            })
        })
        .collect::<Vec<_>>();
    let series = json!({
        "series": {
            "id": 1,
            "name": "Harbour Lights",
            "firstAired": day(0),
            "seasonTypes": [{"id": 1, "type": "official"}],
            "remoteIds": [{"sourceName": "TheMovieDB.com", "id": "2"}]
        },
        "episode_orders": {"official": ours},
        "episode_order_complete": {"official": true}
    });
    let seasons = json!([{"id": 3, "season_number": 1, "episode_count": theirs.len()}]);
    let show = json!({
        "id": 2, "name": "Harbour Lights", "first_air_date": day(0), "seasons": seasons
    });
    let season = json!({"id": 3, "season_number": 1, "episodes": theirs});
    publish_source(
        url,
        "com.thetvdb",
        &["series"],
        &[("series:1", series, json!({}))],
    );
    publish_source(
        url,
        "org.themoviedb",
        &["tv", "season"],
        &[
            ("tv:2", show, json!({})),
            ("season:3", season, json!({"parent": "tv:2"})),
        ],
    );
}

fn episodes(tvdb: &str, tmdb: &str) -> String {
    format!(
        "com.thetvdb://series/1 :: episode(episode={tvdb}, order=official, season=1) <=> \
         org.themoviedb://tv/2 :: episode(episode={tmdb}, season=1)"
    )
}

#[test]
fn mappings_follow_the_sources_and_stay_when_nothing_changes() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    initialize_collection(&fixture);
    publish_season(url, 1..=12, 1..=12);
    let (first, mappings) = commit(url, &fixture, &[]);
    assert_eq!(first.changes.added + 1, mappings.len());
    assert!(mappings.contains(&episodes("1..12", "1..12")));

    let (idle, unchanged) = commit(url, &fixture, &[]);
    assert_eq!(idle.changes.kept, first.changes.added);
    assert!(idle.commit.is_none());
    assert_eq!(unchanged, mappings);

    publish_season(url, 0..=11, 1..=12);
    let (_, mappings) = commit(url, &fixture, &[]);
    assert!(mappings.contains(&episodes("0..11", "1..12")));
    assert!(!mappings.contains(&episodes("1..12", "1..12")));
}

#[test]
fn a_preview_shows_what_the_next_run_does() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    initialize_collection(&fixture);
    publish_season(url, 1..=12, 1..=12);
    commit(url, &fixture, &[]);
    let cli = RUNNER.cli(url);
    let corpus = fixture.root().to_str().unwrap();
    cli(&["corpus", "index", "--corpus", corpus]);

    publish_season(url, 0..=11, 1..=12);
    let judged = format!("{}/discovery/audit.toml", RUNNER.directory);
    let preview = cli(&["discovery", "preview", "--audit", &judged]);
    assert!(preview["added"].as_u64() > Some(0), "{preview}");
    let (next, _) = commit(url, &fixture, &[]);
    assert_eq!(preview["patch_digest"], json!(next.patch_digest));
}

#[test]
fn contributions_stay_and_everything_else_fits_around_them() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    publish_season(url, 1..=12, 1..=12);
    let contributed = |statement: String| {
        let fixture = Repository::init();
        initialize_collection(&fixture);
        fixture.write(SHOWS, format!("# From a person\n{statement}\n"));
        fixture.commit();
        let (report, mappings) = commit(url, &fixture, &[]);
        assert_eq!(report.changes.removed, 0);
        assert!(mappings.contains(&statement));
        mappings
    };
    let split = [episodes("1..6", "1..6"), episodes("8..12", "8..12")];

    let mappings = contributed(episodes("7", "7").replace("<=>", "!<=>"));
    assert!(split.iter().all(|part| mappings.contains(part)));

    let mappings = contributed(episodes("7", "13"));
    assert!(split.iter().all(|part| mappings.contains(part)));

    let unrelated = episodes("7", "8").replace("<=>", "!<=>");
    assert!(contributed(unrelated).contains(&episodes("1..12", "1..12")));

    let shows = "com.thetvdb://series/1 !<=> org.themoviedb://tv/2".to_owned();
    assert!(
        contributed(shows)
            .iter()
            .all(|mapping| !mapping.contains(" <=> "))
    );
}

#[test]
fn contributions_follow_episodes_that_get_another_number() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    initialize_collection(&fixture);
    publish_season(url, 1..=12, 1..=12);
    let contributed = episodes("3", "4");
    fixture.write(SHOWS, format!("# From a person\n{contributed}\n"));
    fixture.commit();
    let (_, mappings) = commit(url, &fixture, &[]);
    assert!(mappings.contains(&contributed));
    assert!(commit(url, &fixture, &[]).0.commit.is_none());

    publish_season(url, 0..=11, 1..=12);
    let (_, mappings) = commit(url, &fixture, &[]);
    assert!(!mappings.contains(&contributed));
    assert!(mappings.contains(&episodes("2", "4")));
}

#[test]
fn an_unusual_loss_waits_until_a_person_approves_it() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    initialize_collection(&fixture);
    let imdb = |id: u32| format!("tt{id:07}");
    let tmdb = |id| json!({"id": id, "title": format!("Film {id}"), "imdb_id": imdb(id)});
    let tvdb = |id| {
        let remote = json!([{"sourceName": "IMDB", "id": imdb(id)}]);
        json!({"id": id, "name": format!("Film {id}"), "remoteIds": remote})
    };
    let movies = |source, movie: &dyn Fn(u32) -> Value| {
        let movies = (1..=70).map(|id| (format!("movie:{id}"), movie(id)));
        let movies = movies.collect::<Vec<_>>();
        let records = movies
            .iter()
            .map(|(key, movie)| (key.as_str(), movie.clone(), json!({})));
        publish_source(url, source, &["movie"], &records.collect::<Vec<_>>());
    };
    movies("org.themoviedb", &tmdb);
    movies("com.thetvdb", &tvdb);
    let delete = |ids: RangeInclusive<u32>| {
        let mut store = PostgresStore::connect(url, "com.thetvdb", &["movie"]).unwrap();
        store.begin().unwrap();
        let deletion = |id| {
            let update = Update::deletion(&json!({"id": id}), json!({})).unwrap();
            (format!("movie:{id}"), update)
        };
        store
            .commit(Commit {
                state: &json!({}),
                seen: &[],
                run_id: "deletion",
                batch: &Batch {
                    updates: ids.map(deletion).collect(),
                },
            })
            .unwrap();
        store.finish().unwrap();
        index_native(url, "com.thetvdb").unwrap();
    };

    let (first, _) = commit(url, &fixture, &[]);
    assert_eq!(first.changes.added, 70);

    delete(1..=1);
    let (routine, _) = commit(url, &fixture, &[]);
    assert_eq!(routine.changes.removed, 1);
    assert!(routine.commit.is_some());

    delete(2..=60);
    let (held, mappings) = commit(url, &fixture, &[]);
    assert!(held.awaiting_review && held.commit.is_none());
    assert_eq!(held.alerts.len(), 2);
    assert_eq!(mappings.len(), 70);

    let digest = held.patch_digest.to_string();
    let (approved, mappings) = commit(url, &fixture, &["--approve", &digest]);
    assert_eq!(approved.changes.removed, 59);
    assert!(approved.commit.is_some());
    assert_eq!(mappings.len(), 11);
}

#[test]
fn suggestions_are_settled_only_after_a_push() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    let path = fixture.root();
    let base = initialize_collection(&fixture);
    publish_catalogs(url);
    let mut corpus = Corpus::local_inferred(fixture.git.clone(), "refs/heads/main").unwrap();
    let snapshot = corpus.refresh().unwrap();
    let runtime = super::runtime();
    let pool = runtime.block_on(sqlx::PgPool::connect(url)).unwrap();
    let options = options();
    let discover =
        |sink| runtime.block_on(run(&pool, url, snapshot.clone(), sink, &options, |_| {}));
    let certain = || {
        let count = "SELECT count(*) FROM discovery.proposal WHERE tier = 'commit'";
        let count = sqlx::query_scalar::<_, i64>(count).fetch_one(&pool);
        runtime.block_on(count).unwrap() as usize
    };
    let staged = discover(Sink::Propose).unwrap().changes.added;
    assert!(staged > 0);
    assert_eq!(certain(), staged);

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
            if matches!(step, Progress::Writing(_)) {
                cancel.cancel();
            }
        },
    ));
    assert_eq!(cancelled.err().unwrap().to_string(), "Job cancelled");
    assert_eq!(git(path, &["rev-parse", "main"]).trim(), base);
    assert_eq!(certain(), staged);

    let rejected = discover(Sink::Publish(&corpus, &|_, _| {
        Box::pin(async { Err(std::io::Error::other("rejected push").into()) })
    }));
    assert_eq!(rejected.err().unwrap().to_string(), "rejected push");
    assert_eq!(certain(), staged);

    git(path, &["update-ref", "refs/heads/main", &base]);
    let pushed = discover(Sink::Publish(&corpus, &|from, to| {
        assert_eq!(from.as_str(), base);
        assert_eq!(to.as_str(), git(path, &["rev-parse", "main"]).trim());
        Box::pin(async { Ok(()) })
    }));
    let pushed = pushed.unwrap();
    assert_eq!(pushed.changes.added, staged);
    assert!(pushed.commit.is_some());
    assert_eq!(certain(), 0);
}

#[test]
#[ignore = "subprocess of an_interrupted_publication_is_finished_by_the_next_run"]
fn publication_worker() {
    let path = std::env::current_dir().unwrap();
    let url = std::env::var("PUBLICATION_DATABASE").unwrap();
    let pause = std::env::var("PUBLICATION_PAUSE").unwrap();
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let git = GitRepository::open(&path).unwrap();
    let mut corpus = Corpus::local_inferred(git, "refs/heads/main").unwrap();
    let snapshot = corpus.refresh().unwrap();
    super::runtime().block_on(async {
        let pool = sqlx::PgPool::connect(&url).await.unwrap();
        let (sink, options) = (Sink::Commit(&corpus), options());
        let report = run(&pool, &url, snapshot, sink, &options, move |step| {
            if step.to_string() == pause {
                fs::write(path.join(".git/paused"), &pause).unwrap();
                std::thread::sleep(Duration::from_secs(30));
                panic!("the worker was not interrupted");
            }
        });
        report.await.unwrap();
    });
}

fn interrupt(directory: &Path, url: &str, step: Progress) {
    let paused = directory.join(".git/paused");
    let mut worker = Command::new(std::env::current_exe().unwrap())
        .current_dir(directory)
        .env("PUBLICATION_DATABASE", url)
        .env("PUBLICATION_PAUSE", step.to_string())
        .args([
            "--ignored",
            "--exact",
            "discovery::publication::publication_worker",
        ])
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !paused.exists() {
        assert!(worker.try_wait().unwrap().is_none(), "no {step:?}");
        assert!(Instant::now() < deadline, "no {step:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
    worker.kill().unwrap();
    assert!(!worker.wait().unwrap().success());
    fs::remove_file(paused).unwrap();
}

#[test]
fn an_interrupted_publication_is_finished_by_the_next_run() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    let base = initialize_collection(&fixture);
    publish_season(url, 1..=12, 1..=12);
    let head = || {
        git(fixture.root(), &["rev-parse", "main"])
            .trim()
            .to_owned()
    };

    interrupt(fixture.root(), url, Progress::Publishing);
    assert_eq!(head(), base);

    interrupt(fixture.root(), url, Progress::Finishing);
    let published = head();
    assert_ne!(published, base);

    let (recovered, mappings) = commit(url, &fixture, &[]);
    assert_eq!(recovered.commit.unwrap(), published);
    assert_eq!(head(), published);
    assert!(mappings.contains(&episodes("1..12", "1..12")));
}
