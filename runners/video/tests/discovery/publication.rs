use serde_json::json;
use trakkin_mappings_corpus::{
    Corpus,
    testing::{Repository, git},
};
use trakkin_mappings_discovery::{JobControl, Options, Report, RuleSet, Sink, Stage, run};
use trakkin_mappings_source::{
    storage::{Batch, Commit, PostgresStore, Update, index_native},
    testing::{Database, publish_source},
};

use super::{initialize_collection, publish_catalogs, rules};
use crate::RUNNER;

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
fn publication_continues_past_uncertain_entries() {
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
    let first = discover();
    assert_eq!(first.unavailable, 1);
    assert!(first.commit.is_some());

    let mut store = PostgresStore::connect(url, "com.thetvdb", &["movie"]).unwrap();
    store.begin().unwrap();
    store
        .commit(Commit {
            state: &json!({}),
            seen: &[],
            run_id: "deletion",
            batch: &Batch {
                updates: std::collections::BTreeMap::from([(
                    "movie:1".into(),
                    Update::deletion(&json!({"id": 1}), json!({})).unwrap(),
                )]),
            },
        })
        .unwrap();
    store.finish().unwrap();
    index_native(url, "com.thetvdb").unwrap();
    let routine = discover();
    assert_eq!(routine.withdraw, 1);
    assert!(routine.commit.is_some());
}
