use std::time::Duration;

use serde_json::{Value, json};
use trakkin_mappings_corpus::testing::Repository;
use trakkin_mappings_discovery::proposals::{Filter, Store};
use trakkin_mappings_source::{
    storage::PostgresStore,
    testing::{Database, publish},
};

use super::{SHARD, initialize_collection, publish_catalogs, server::ReviewServer};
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
        let previous = web.page("/contribute", &[]).await;
        assert!(!previous["selectable"].as_array().unwrap().is_empty());
        let mut lock = pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE discovery.identifier_pair IN ACCESS EXCLUSIVE MODE")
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
                     WHERE relation = 'discovery.identifier_pair'::regclass AND NOT granted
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
        let current = web.page("/contribute", &[]).await;
        assert_eq!(current["selectable"], previous["selectable"]);
        let retry = web.manage_job(run).await.json::<Value>().await.unwrap();
        web.wait_for_job(&retry["id"], "succeeded").await;
    });
}

#[test]
fn review_checks_every_selected_version_before_saving_the_draft() {
    with_suggestions(false, async |web, pool| {
        let page = web.page("/contribute", &[]).await;
        assert_eq!(page["selectable"], json!([]));
        let first = &page["rows"][0]["key"];
        let second = &page["rows"][1]["key"];
        let accept = async |versions| web.accept(versions).await.status();
        assert_eq!(accept(json!([first, second])).await, 403);
        grant_admin(&pool).await;
        assert_eq!(web.page("/admin/jobs", &[]).await["auto_publish"], false);
        assert_eq!(accept(json!([first, first])).await, 409);
        let retired = format!("sha256:{}", "0".repeat(64));
        assert_eq!(accept(json!([first, retired])).await, 409);
        assert_eq!(accept(json!([first, second])).await, 204);
        assert_eq!(accept(json!([first, second])).await, 409);
        let draft = web.page("/changes", &[]).await;
        assert_eq!(draft["drafts"].as_array().unwrap().len(), 2);
        assert_eq!(draft["version"], 1);
        let remaining = web.page("/contribute", &[("limit", "2")]).await;
        assert_eq!(remaining["capacity"], 98);
        assert_eq!(remaining["rows"][0]["key"], page["rows"][2]["key"]);
        assert_eq!(remaining["rows"].as_array().unwrap().len(), 2);
        sqlx::query("INSERT INTO mappings_web.dismissal (account, proposal) VALUES (7, $1)")
            .bind(remaining["rows"][0]["key"].as_str().unwrap())
            .execute(&pool)
            .await
            .unwrap();
        let pending = web.page("/contribute", &[("limit", "1")]).await;
        assert_eq!(pending["rows"][0]["key"], remaining["rows"][1]["key"]);
    });
}

#[test]
fn review_checks_pending_acquisitions_for_dependencies_and_their_parents() {
    with_suggestions(false, async |web, pool| {
        grant_admin(&pool).await;
        sqlx::query(
            "UPDATE discovery.proposal
             SET
                 dependencies = jsonb_build_array(jsonb_build_object(
                     'reference', p.reference, 'revision', p.revision
                 ))
             FROM ingestion.native_projection p
             WHERE p.reference = 'org.themoviedb://season/5'",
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
        for (root, blocked) in [("tv:4", true), ("season:5", true), ("tv:5", false)] {
            sqlx::query("UPDATE ingestion.acquisitions SET root = $1")
                .bind(root)
                .execute(&pool)
                .await
                .unwrap();
            let page = web.page("/contribute", &[]).await;
            let rows = page["rows"].as_array().unwrap();
            assert!(!rows.is_empty());
            let selectable = page["selectable"].as_array().unwrap();
            assert_eq!(selectable.len(), if blocked { 0 } else { rows.len() });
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
        let manual = web.page("/contribute", &[]).await;
        assert_eq!(manual["rows"], json!([]));
        assert!(
            manual["search_hints"]["fields"]
                .as_array()
                .unwrap()
                .iter()
                .all(|field| field["name"] != "tier")
        );
        assert_eq!(web.accept(json!([version])).await.status(), 409);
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
    let sources = RUNNER
        .sources
        .iter()
        .map(|source| source.namespace.to_owned())
        .collect::<Vec<_>>();
    let proposals = |revision: &str| {
        runtime
            .block_on(store.list(revision, Filter::default(), &sources, 100))
            .unwrap()
            .unwrap()
    };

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
