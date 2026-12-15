use anyhow::Result;
use chrono::{DateTime, Utc};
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
fn validates_five_field_utc_cron_schedules() {
    let schedule: Schedule = "0 3 15 * 1".parse().unwrap();
    let now = "2026-11-08T04:00:00Z".parse().unwrap();
    let monday = schedule.next(now).unwrap();
    assert_eq!(
        monday,
        "2026-11-09T03:00:00Z".parse::<DateTime<Utc>>().unwrap()
    );
    assert_eq!(
        schedule.next(monday).unwrap(),
        "2026-11-15T03:00:00Z".parse::<DateTime<Utc>>().unwrap()
    );
    for invalid in ["@daily", "0 0 3 * * *", "0 25 * * *", "0 0 30 2 *"] {
        assert!(invalid.parse::<Schedule>().is_err(), "{invalid}");
    }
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
        assert!(!held.update("Waiting for lock").await?);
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
        let mut resumed = queue.claim(Worker::Catalog).await?.unwrap();
        assert_eq!(resumed.id, id);
        assert!(queue.cancel(id).await?);
        assert!(resumed.update("Stopping").await?);
        assert_eq!(resumed.finish(false, "").await?, Status::Cancelled);
        assert!(!queue.cancel(id).await?);
        let retry = queue.submit(Job::Sync, None, Origin::Admin).await?.unwrap();
        assert_ne!(id, retry);
        assert!(queue.cancel(retry).await?);
        assert!(queue.claim(Worker::Catalog).await?.is_none());
        Ok(())
    })
}

#[test]
fn discovery_cancellation_and_finalization_are_mutually_exclusive() -> Result<()> {
    with_queue(async |queue| {
        let lease = queue.foreground(Job::Discovery, None).await?;
        assert!(queue.cancel(lease.id).await?);
        assert!(queue.begin_finalization(lease.id).await.is_err());
        assert_eq!(lease.finish(false, "").await?, Status::Cancelled);

        let lease = queue.foreground(Job::Discovery, None).await?;
        queue.begin_finalization(lease.id).await?;
        assert!(!queue.cancel(lease.id).await?);
        assert_eq!(
            queue.overview(0, None).await?.active[0].status,
            Status::Finalizing
        );
        assert_eq!(lease.finish(true, "").await?, Status::Succeeded);
        Ok(())
    })
}

#[test]
fn disabling_a_schedule_retires_interrupted_work_but_preserves_manual_requests() -> Result<()> {
    with_queue(async |queue| {
        queue
            .configure(
                &[(Job::Sync, Some("0 3 * * *".parse()?))],
                Utc::now() - chrono::Duration::days(2),
            )
            .await?;
        queue.tick().await?;
        let lease = queue.claim(Worker::Catalog).await?.unwrap();
        let interrupted = lease.id;
        drop(lease);
        let manual = queue
            .submit(Job::Index, None, Origin::Admin)
            .await?
            .unwrap();
        queue.configure(&[(Job::Sync, None)], Utc::now()).await?;
        let next = queue.claim(Worker::Catalog).await?.unwrap();
        assert_eq!(next.id, manual);
        let runs = queue.overview(0, None).await?.recent;
        assert_eq!(runs[0].id, interrupted);
        assert_eq!(runs[0].status, Status::Cancelled);
        Ok(())
    })
}

#[test]
fn missed_schedules_coalesce_and_failed_sync_blocks_scheduled_discovery() -> Result<()> {
    with_queue(async |queue| {
        let schedules = [
            (Job::Sync, Some("0 */6 * * *".parse()?)),
            (Job::Discovery, Some("0 3 * * *".parse()?)),
        ];
        queue
            .configure(&schedules, Utc::now() - chrono::Duration::days(2))
            .await?;
        queue.configure(&schedules, Utc::now()).await?;
        queue.tick().await?;
        queue.tick().await?;
        assert_eq!(queue.overview(0, None).await?.active.len(), 2);
        let sync = queue.claim(Worker::Catalog).await?.unwrap();
        assert_eq!(sync.job, Job::Sync);
        sync.finish(false, "Offline").await?;
        queue.tick().await?;
        assert!(queue.claim(Worker::Catalog).await?.is_none());
        sqlx::query("UPDATE maintenance.schedule SET retry_at = now() WHERE job = 'sync'")
            .execute(&queue.pool)
            .await?;
        queue.tick().await?;
        let retry = queue.claim(Worker::Catalog).await?.unwrap();
        assert_eq!(retry.job, Job::Sync);
        retry.finish(true, "Done").await?;
        let proposal = queue.claim(Worker::Catalog).await?.unwrap();
        assert_eq!(proposal.job, Job::Discovery);
        proposal.finish(true, "Done").await?;
        queue.tick().await?;
        assert!(queue.claim(Worker::Catalog).await?.is_none());
        assert_eq!(queue.overview(0, None).await?.recent.len(), 3);
        Ok(())
    })
}
