use std::time::Duration;

use serde_json::{Value, json};
use trakkin_mappings_corpus::testing::Repository;
use trakkin_mappings_discovery::proposals::{Proposal, Queue, Store};
use trakkin_mappings_source::{
    storage::{PostgresStore, catalog::Catalog, filters::Filters, search::Search},
    testing::{Database, filter_query, publish},
};

use super::{SHARD, initialize_collection, publish_catalogs, server::ReviewServer, suggestions};
use crate::RUNNER;

async fn grant_admin(pool: &sqlx::PgPool) {
    sqlx::query("UPDATE mappings_web.account SET role = 'admin' WHERE id = 7")
        .execute(pool)
        .await
        .unwrap();
}

fn with_suggestions(auto_publish: bool, test: impl AsyncFnOnce(ReviewServer, sqlx::PgPool)) {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    initialize_collection(&fixture);
    publish_catalogs(url);
    let cli = RUNNER.cli(url);
    cli(&[
        "corpus",
        "index",
        "--corpus",
        fixture.root().to_str().unwrap(),
    ]);
    cli(&["discovery", "propose"]);

    super::runtime().block_on(async {
        let pool = sqlx::PgPool::connect(url).await.unwrap();
        let web = ReviewServer::start(url, &pool, auto_publish).await;
        test(web, pool).await;
    });
}

#[test]
fn maintenance_requires_an_admin_and_the_ui_stays_responsive_while_sync_waits() {
    let db = Database::start();
    super::runtime().block_on(async {
        let pool = sqlx::PgPool::connect(db.url.as_str()).await.unwrap();
        let web = ReviewServer::start(db.url.as_str(), &pool, false).await;
        let request = json!({
            "action": "run",
            "job": "sync",
            "source": "net.myanimelist",
            "csrf": "fixture"
        });
        assert_eq!(web.manage_job(request.clone()).await.status(), 403);
        grant_admin(&pool).await;
        let invalid = json!({"action": "run", "job": "index", "csrf": "invalid"});
        assert_eq!(web.manage_job(invalid).await.status(), 403);
        let missing =
            json!({"action": "run", "job": "sync", "source": "missing", "csrf": "fixture"});
        assert_eq!(web.manage_job(missing).await.status(), 400);

        let mut held = pool.acquire().await.unwrap();
        sqlx::query(
            "SELECT pg_advisory_lock(hashtextextended('trakkin-upstream:api.tenrai.org', 0))",
        )
        .execute(&mut *held)
        .await
        .unwrap();
        let response = web.manage_job(request.clone()).await;
        assert_eq!(response.status(), 202);
        let id = &response.json::<Value>().await.unwrap()["id"];
        web.wait_for_job(id, "running").await;
        assert_eq!(web.manage_job(request).await.status(), 409);
        assert_eq!(web.page("/session", &[]).await["runner"], "Video");
        let index = web
            .manage_job(json!({
                "action": "run",
                "job": "index",
                "source": "net.myanimelist",
                "csrf": "fixture"
            }))
            .await;
        assert_eq!(index.status(), 202);
        let index_id = &index.json::<Value>().await.unwrap()["id"];
        web.wait_for_job(index_id, "queued").await;
        web.cancel_job(id).await;
        web.wait_for_job(index_id, "succeeded").await;
    });
}

#[test]
fn cancelling_discovery_interrupts_matching_and_preserves_suggestions() {
    with_suggestions(false, async |web, pool| {
        grant_admin(&pool).await;
        let previous = web.page("/suggestions", &[]).await;
        assert_ne!(previous["pairs"], json!([]));
        let mut lock = pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE ingestion.item_link IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *lock)
            .await
            .unwrap();

        let run = json!({"action": "run", "job": "discovery", "csrf": "fixture"});
        let response = web.manage_job(run.clone()).await;
        assert_eq!(response.status(), 202);
        let id = &response.json::<Value>().await.unwrap()["id"];
        let waiting = async || {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(
                     SELECT 1 FROM pg_locks
                     WHERE relation = 'ingestion.item_link'::regclass AND NOT granted
                 )",
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        };
        tokio::time::timeout(Duration::from_secs(12), async {
            while !waiting().await {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap();
        web.cancel_job(id).await;
        assert!(!waiting().await);
        lock.rollback().await.unwrap();
        let current = web.page("/suggestions", &[]).await;
        assert_eq!(current["pairs"], previous["pairs"]);
        let retry = web.manage_job(run).await.json::<Value>().await.unwrap();
        web.wait_for_job(&retry["id"], "succeeded").await;
    });
}

#[test]
fn suggestions_can_be_filtered_and_opened_by_visitors() {
    with_suggestions(false, async |web, _| {
        web.check_login().await;
        web.check_filters().await;
        let page = web.page("/suggestions", &[]).await;
        let first = &page["pairs"][0]["proposals"][0];
        web.open(first.as_str().unwrap()).await;
    });
}

#[test]
fn suggestions_are_listed_page_by_page_and_found_by_facts_of_their_entries() {
    with_suggestions(false, async |_, pool| {
        let revision: String = sqlx::query_scalar("SELECT base FROM discovery.queue")
            .fetch_one(&pool)
            .await
            .unwrap();
        let store = Store::new(pool.clone());
        let ids = |proposals: &[Proposal]| {
            let ids = proposals.iter().map(|proposal| proposal.id.clone());
            ids.collect::<Vec<_>>()
        };
        let all = suggestions(&store, &revision, &Queue::default()).await;
        let mut paged = Vec::new();
        let mut start = Some(0);
        while let Some(at) = start {
            let page = store.pairs(&revision, &Queue::default(), at, 1).await;
            let page = page.unwrap().unwrap();
            assert_eq!(page.pairs.len(), 1);
            let pairs = page.pairs.into_iter();
            paged.extend(pairs.flat_map(|pair| ids(&pair.proposals)));
            start = page.next;
        }
        assert_eq!(paged, ids(&all));

        let mut fields = trakkin_mappings_discovery::proposals::fields(false);
        let observed = Catalog::new(pool).observed_fields().await.unwrap();
        fields.extend(observed.metadata);
        let filters = filter_query(
            "all",
            &[
                ("tier", "eq", &["commit"]),
                ("confidence", "ge", &["50"]),
                ("co.anilist.episode_duration_minutes", "bt", &["23", "25"]),
                ("co.anilist.status", "ni", &["CANCELLED"]),
            ],
        );
        let queue = Queue {
            search: Search {
                term: "First Run",
                filters: Filters::parse(&filters, &fields).unwrap(),
                ..Search::default()
            },
            ..Queue::default()
        };
        let found = suggestions(&store, &revision, &queue).await;
        assert!(!found.is_empty() && found.len() < all.len());
        let media = "co.anilist://media/1";
        assert!(
            found
                .iter()
                .all(|p| p.root.as_str() == media || p.counterpart.as_str() == media)
        );
    });
}

#[test]
fn review_checks_every_selected_version_before_saving_the_draft() {
    with_suggestions(false, async |web, pool| {
        let page = web.page("/suggestions", &[]).await;
        let pairs = page["pairs"].as_array().unwrap();
        let versions = |pairs: &[Value]| {
            json!(
                pairs
                    .iter()
                    .flat_map(|pair| pair["proposals"].as_array().unwrap())
                    .collect::<Vec<_>>()
            )
        };
        let first = versions(&pairs[..1]);
        let two = versions(&pairs[..2]);
        let decide =
            async |action, proposals: &Value| web.decide(action, proposals.clone()).await.status();
        assert_eq!(decide("accept", &two).await, 403);
        grant_admin(&pool).await;
        assert_eq!(web.page("/admin/jobs", &[]).await["auto_publish"], false);
        assert_eq!(decide("accept", &json!([first[0], first[0]])).await, 409);
        let retired = format!("sha256:{}", "0".repeat(64));
        assert_eq!(decide("accept", &json!([first[0], retired])).await, 409);
        assert_eq!(decide("accept", &two).await, 204);
        assert_eq!(decide("accept", &two).await, 409);
        let accepted = two.as_array().unwrap().len();
        let draft = web.page("/draft", &[]).await;
        assert_eq!(draft["changes"].as_array().unwrap().len(), accepted);
        assert_eq!(draft["version"], 1);
        let remaining = web.page("/suggestions", &[("limit", "1")]).await;
        assert_eq!(remaining["capacity"], 100 - accepted);
        assert_eq!(remaining["total"], pairs.len() - 2);
        assert_eq!(remaining["pairs"], json!([pairs[2]]));
        assert_eq!(decide("dismiss", &versions(&pairs[2..3])).await, 204);
        let pending = web.page("/suggestions", &[("limit", "1")]).await;
        assert_eq!(pending["pairs"], json!([pairs[3]]));
    });
}

#[test]
fn review_waits_for_pending_acquisitions_of_dependencies() {
    with_suggestions(false, async |web, pool| {
        grant_admin(&pool).await;
        sqlx::query(
            "UPDATE discovery.proposal
             SET
                 dependencies = jsonb_build_array(jsonb_build_object(
                     'reference', p.reference, 'revision', p.revision
                 ))
             FROM ingestion.native_projection p
             WHERE p.reference = 'org.themoviedb://tv/4'",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO ingestion.acquisitions (
                 source, scope, root, token, descriptor, required_verification
             ) VALUES ('org.themoviedb', 'season,tv', 'tv:4', 'fixture', '{}', 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        for (root, blocked) in [("tv:4", true), ("tv:5", false)] {
            sqlx::query("UPDATE ingestion.acquisitions SET root = $1")
                .bind(root)
                .execute(&pool)
                .await
                .unwrap();
            let page = web.page("/suggestions", &[]).await;
            let pairs = page["pairs"].as_array().unwrap();
            assert!(!pairs.is_empty());
            assert!(pairs.iter().all(|pair| pair["current"] == !blocked));
        }
    });
}

#[test]
fn auto_publish_hides_previously_staged_eligible_suggestions() {
    with_suggestions(true, async |web, pool| {
        let version: String = sqlx::query_scalar(
            "SELECT version FROM discovery.proposal WHERE tier = 'commit' LIMIT 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        grant_admin(&pool).await;
        assert_eq!(web.page("/admin/jobs", &[]).await["auto_publish"], true);
        let manual = web.page("/suggestions", &[]).await;
        assert_eq!(manual["pairs"], json!([]));
        assert!(
            manual["search_hints"]["fields"]
                .as_array()
                .unwrap()
                .iter()
                .all(|field| field["name"] != "tier")
        );
        let accepted = web.decide("accept", json!([version])).await;
        assert_eq!(accepted.status(), 409);
    });
}

#[test]
fn review_queue_survives_unrelated_commits_and_retires_changed_evidence() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    let initial = initialize_collection(&fixture);
    publish_catalogs(url);
    let runtime = super::runtime();
    let pool = runtime.block_on(sqlx::PgPool::connect(url)).unwrap();
    let store = Store::new(pool);
    let cli = RUNNER.cli(url);
    let index = || {
        cli(&[
            "corpus",
            "index",
            "--corpus",
            fixture.root().to_str().unwrap(),
        ])
    };
    let proposals =
        |revision: &str| runtime.block_on(suggestions(&store, revision, &Queue::default()));

    index();
    cli(&["discovery", "propose"]);
    let previous = proposals(&initial);
    assert!(!previous.is_empty());
    let assert_unchanged = |revision: &str| {
        let current = proposals(revision);
        assert_eq!(current.len(), previous.len());
        for old in &previous {
            assert!(
                current
                    .iter()
                    .any(|new| new.id == old.id && new.version == old.version && new.current)
            );
        }
    };

    cli(&["discovery", "propose"]);
    assert_unchanged(&initial);

    fixture.write(SHARD, "a://one => b://one\na://two => b://two\n");
    let unrelated = fixture.commit().to_string();
    index();
    assert_unchanged(&unrelated);

    fixture.write(
        "mappings/com.thetvdb+org.themoviedb/ab/c.trk",
        "# Curator correction\ncom.thetvdb://movie/9 !<=> org.themoviedb://movie/8\n",
    );
    let related = fixture.commit().to_string();
    index();
    let changed = proposals(&related);
    assert!(changed.iter().any(|p| !p.current));
    assert!(changed.iter().any(|p| p.current));
    assert!(
        changed
            .iter()
            .all(|p| p.current != p.statement.contains("movie/9"))
    );
    cli(&["discovery", "propose"]);
    assert!(
        proposals(&related)
            .iter()
            .all(|p| !p.statement.contains("movie/9"))
    );
    let removed = previous
        .iter()
        .find(|p| p.statement.contains("movie/9"))
        .unwrap();
    let history = cli(&["discovery", "proposal-history", &removed.id.to_string()]);
    assert_eq!(history.as_array().unwrap().len(), 1);
    assert_eq!(
        history[0]["proposal"]["version"],
        removed.version.to_string()
    );
    assert!(history[0]["retired_by"].is_string());

    let mut store = PostgresStore::connect(url, "co.anilist", &["media"]).unwrap();
    store.begin().unwrap();
    publish(
        &mut store,
        &[("media:1", json!({"id": 1, "idMal": 42}), json!({}))],
    );
    store.finish().unwrap();
    let lagging = proposals(&related);
    assert!(
        lagging
            .iter()
            .any(|p| !p.current && p.statement.contains("media/1"))
    );
    assert!(lagging.iter().any(|p| p.current));
}
