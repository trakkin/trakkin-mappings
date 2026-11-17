use anyhow::Result;
use sqlx::PgPool;
use trakkin_mappings_source::testing::Database;

use super::*;

fn with_queue(test: impl AsyncFnOnce(Queue) -> Result<()>) -> Result<()> {
    let db = Database::start();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let pool = PgPool::connect(db.url.as_str()).await?;
            install(&pool).await?;
            test(Queue::new(pool)).await
        })
}

#[test]
fn history_pages_keep_every_active_job_and_break_ties_by_id() -> Result<()> {
    with_queue(async |queue| {
        sqlx::query(
            "INSERT INTO maintenance.run (job, origin, status, finished_at)
             SELECT
                 CASE WHEN n % 4 = 0 THEN 'corpus' ELSE 'sync' END AS job,
                 'admin' AS origin,
                 'succeeded' AS status,
                 now() AS finished_at
             FROM generate_series(1, 27) AS n",
        )
        .execute(&queue.pool)
        .await?;
        let id = queue
            .submit(Job::Index, None, Origin::Admin)
            .await?
            .unwrap();
        let first = queue.overview(0, None).await?;
        assert_eq!(first.active[0].id, id);
        assert_eq!(first.recent.len(), 5);
        assert_eq!(first.recent[0].id, 27);
        assert!(first.has_more);
        let last = queue.overview(5, None).await?;
        assert_eq!(last.active[0].id, id);
        assert_eq!(last.recent.len(), 2);
        assert_eq!(last.recent[0].id, 2);
        assert!(!last.has_more);

        let corpus = queue.overview(0, Some(Job::Corpus)).await?;
        assert_eq!(corpus.active[0].id, id);
        assert_eq!(corpus.timings.len(), first.timings.len());
        assert_eq!(corpus.recent.len(), 5);
        assert!(corpus.recent.iter().all(|run| run.job == Job::Corpus));
        assert!(corpus.has_more);
        let last = queue.overview(1, Some(Job::Corpus)).await?;
        assert_eq!(last.recent.len(), 1);
        assert_eq!(last.recent[0].id, 4);
        assert!(!last.has_more);
        Ok(())
    })
}

#[test]
fn an_interrupted_job_resumes_under_a_single_owner_and_keeps_its_id() -> Result<()> {
    with_queue(async |queue| {
        let id = queue.submit(Job::Sync, None, Origin::Admin).await?.unwrap();
        assert!(
            queue
                .submit(Job::Sync, None, Origin::Admin)
                .await?
                .is_none()
        );
        assert!(
            queue
                .submit(Job::Sync, Some("example.left"), Origin::Admin)
                .await?
                .is_none()
        );
        let mut held = queue.claim(Worker::Catalog).await?.unwrap();
        held.update("Waiting for lock").await?;
        assert!(queue.claim(Worker::Catalog).await?.is_none());
        assert!(queue.foreground(Job::Discovery, None).await.is_err());
        queue.submit(Job::Corpus, None, Origin::Admin).await?;
        let corpus = queue.claim(Worker::Corpus).await?.unwrap();
        corpus.finish(true, "Indexed").await?;
        let overview = queue.overview(0, None).await?;
        assert_eq!(
            overview.active[0].progress.as_deref(),
            Some("Waiting for lock")
        );
        assert_eq!(overview.recent[0].status, Status::Succeeded);
        drop(held);
        let resumed = queue.claim(Worker::Catalog).await?.unwrap();
        assert_eq!(resumed.id, id);
        resumed.finish(false, "Offline").await?;
        let retry = queue.submit(Job::Sync, None, Origin::Admin).await?.unwrap();
        assert_ne!(id, retry);
        Ok(())
    })
}
