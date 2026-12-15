use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use sqlx::{Connection, PgConnection, PgPool, Postgres, Transaction};

use super::{Job, Origin, Overview, Run, Status, schedule};

const JOBS_PER_PAGE: usize = 5;

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Worker {
    Corpus,
    Catalog,
}

#[derive(Clone)]
pub struct Queue {
    pub(super) pool: PgPool,
}

pub struct Lease {
    connection: PgConnection,
    pub id: i64,
    pub job: Job,
    pub source: Option<String>,
}

impl Queue {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn overview(&self, page: u32, job: Option<Job>) -> Result<Overview> {
        let mut active = sqlx::query_as::<_, Run>(
            "SELECT
                 id, job, source, origin, status, progress,
                 to_char(queued_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS') AS queued_at,
                 to_char(started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS')
                     AS started_at,
                 to_char(finished_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS')
                     AS finished_at
             FROM (
                 SELECT * FROM maintenance.run WHERE finished_at IS NULL
                 UNION ALL
                 (
                     SELECT * FROM maintenance.run
                     WHERE finished_at IS NOT NULL AND ($1::text IS NULL OR job = $1)
                     ORDER BY finished_at DESC, id DESC LIMIT $2 OFFSET $3
                 )
             ) AS history
             ORDER BY history.finished_at DESC NULLS FIRST, id DESC",
        )
        .bind(job)
        .bind(JOBS_PER_PAGE as i64 + 1)
        .bind(i64::from(page) * JOBS_PER_PAGE as i64)
        .fetch_all(&self.pool)
        .await?;
        let mut recent = active.split_off(active.partition_point(|run| run.finished_at.is_none()));
        let has_more = recent.len() > JOBS_PER_PAGE;
        recent.truncate(JOBS_PER_PAGE);
        let timings = sqlx::query_as(
            "SELECT
                 jobs.job, s.expression,
                 to_char(
                     coalesce(s.retry_at, s.next_run_at) AT TIME ZONE 'UTC',
                     'YYYY-MM-DD HH24:MI:SS'
                 ) AS next_run,
                 to_char((
                     SELECT max(r.finished_at) FROM maintenance.run AS r
                     WHERE r.job = jobs.job AND r.status = 'succeeded'
                 ) AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS') AS last_success
             FROM
                 unnest(ARRAY['sync', 'index', 'corpus', 'discovery'])
                 WITH ORDINALITY AS jobs (job, ordinality)
             LEFT JOIN maintenance.schedule AS s ON jobs.job = s.job
             ORDER BY jobs.ordinality",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(Overview {
            active,
            recent,
            has_more,
            timings,
        })
    }

    pub async fn submit(
        &self,
        job: Job,
        source: Option<&str>,
        origin: Origin,
    ) -> Result<Option<i64>> {
        let mut tx = self.pool.begin().await?;
        let id = Self::insert(&mut tx, job, source, origin, None).await?;
        tx.commit().await?;
        Ok(id)
    }

    pub async fn insert(
        tx: &mut Transaction<'_, Postgres>,
        job: Job,
        source: Option<&str>,
        origin: Origin,
        scheduled: Option<DateTime<Utc>>,
    ) -> Result<Option<i64>> {
        ensure!(
            source.is_none() || job.accepts_source(),
            "This job does not accept a source"
        );
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('trakkin-queue', 0))")
            .execute(&mut **tx)
            .await?;
        Ok(sqlx::query_scalar(
            "INSERT INTO maintenance.run (job, source, origin, scheduled_for)
             SELECT $1 AS job, $2 AS source, $3 AS origin, $4 AS scheduled_for
             WHERE
                 NOT EXISTS (
                     SELECT 1 FROM maintenance.run AS pending
                     WHERE
                         pending.job = $1 AND pending.finished_at IS NULL
                         AND (
                             $2::text IS NULL
                             OR pending.source IS NULL
                             OR pending.source = $2
                         )
                 )
             RETURNING id",
        )
        .bind(job)
        .bind(source)
        .bind(origin)
        .bind(scheduled)
        .fetch_optional(&mut **tx)
        .await?)
    }

    pub async fn cancel(&self, id: i64) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let updated = sqlx::query(
            "UPDATE maintenance.run SET
                 status = CASE WHEN status = 'queued' THEN 'cancelled' ELSE 'cancelling' END,
                 finished_at = CASE WHEN status = 'queued' THEN clock_timestamp() END
             WHERE
                 id = $1 AND (
                     status = 'queued'
                     OR (status = 'running' AND job IN ('sync', 'discovery'))
                 )",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() == 0 {
            return Ok(false);
        }
        schedule::advance(&mut tx, id, Status::Cancelled).await?;
        tx.commit().await?;
        Ok(true)
    }

    pub async fn begin_finalization(&self, id: i64) -> Result<()> {
        let result = sqlx::query(
            "UPDATE maintenance.run SET status = 'finalizing'
             WHERE id = $1 AND status = 'running' AND job = 'discovery'",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;
        ensure!(result.rows_affected() == 1, "Job cancelled");
        Ok(())
    }

    pub async fn claim(&self, worker: Worker) -> Result<Option<Lease>> {
        let corpus = worker == Worker::Corpus;
        let waiting: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                 SELECT 1
                 FROM maintenance.run
                 WHERE finished_at IS NULL AND (job = 'corpus') = $1
             )",
        )
        .bind(corpus)
        .fetch_one(&self.pool)
        .await?;
        if !waiting {
            return Ok(None);
        }
        let Some(mut conn) = self.lock(worker).await? else {
            return Ok(None);
        };
        let next: Option<(i64, Job, Option<String>)> = sqlx::query_as(
            "UPDATE maintenance.run SET
                 status = 'running', started_at = clock_timestamp(), progress = NULL
             WHERE
                 id = (
                     SELECT id FROM maintenance.run
                     WHERE
                         status = 'queued' AND (job = 'corpus') = $1
                         AND (job <> 'discovery' OR NOT EXISTS (
                             SELECT 1 FROM maintenance.run AS active
                             WHERE active.job = 'corpus' AND active.finished_at IS NULL
                         ))
                         AND (job <> 'discovery' OR NOT EXISTS (
                             SELECT 1 FROM maintenance.schedule
                             WHERE job IN ('sync', 'corpus') AND next_run_at <= now()
                         ))
                     ORDER BY job = 'discovery', id
                     LIMIT 1 FOR UPDATE SKIP LOCKED
                 )
             RETURNING id, job, source",
        )
        .bind(corpus)
        .fetch_optional(&mut conn)
        .await?;
        Ok(next.map(|(id, job, source)| Lease {
            connection: conn,
            id,
            job,
            source,
        }))
    }

    pub async fn foreground(&self, job: Job, source: Option<&str>) -> Result<Lease> {
        let worker = if job == Job::Corpus {
            Worker::Corpus
        } else {
            Worker::Catalog
        };
        let mut conn = self
            .lock(worker)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Another maintenance job is active"))?;
        let mut tx = conn.begin().await?;
        let id = Self::insert(&mut tx, job, source, Origin::Cli, None)
            .await?
            .ok_or_else(|| anyhow::anyhow!("This job is already queued"))?;
        sqlx::query(
            "UPDATE maintenance.run SET status = 'running', started_at = clock_timestamp()
             WHERE id = $1",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Lease {
            connection: conn,
            id,
            job,
            source: source.map(str::to_owned),
        })
    }

    async fn lock(&self, worker: Worker) -> Result<Option<PgConnection>> {
        let mut conn = self.pool.acquire().await?.detach();
        let name = match worker {
            Worker::Corpus => "trakkin-corpus-worker",
            Worker::Catalog => "trakkin-catalog-worker",
        };
        let acquired: bool =
            sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtextextended($1, 0))")
                .bind(name)
                .fetch_one(&mut conn)
                .await?;
        if !acquired {
            return Ok(None);
        }
        sqlx::query(
            "UPDATE maintenance.run SET
                 status = CASE
                     WHEN status = 'cancelling' THEN 'cancelled'
                     WHEN origin = 'cli' THEN 'failed' ELSE 'queued'
                 END,
                 finished_at = CASE
                     WHEN status = 'cancelling' OR origin = 'cli' THEN clock_timestamp()
                 END,
                 progress = 'Interrupted'
             WHERE
                 (job = 'corpus') = $1
                 AND status IN ('running', 'finalizing', 'cancelling')",
        )
        .bind(worker == Worker::Corpus)
        .execute(&mut conn)
        .await?;
        sqlx::query(
            "UPDATE maintenance.run AS r SET
                 status = 'cancelled', finished_at = clock_timestamp(),
                 progress = 'Schedule changed'
             WHERE
                 (r.job = 'corpus') = $1 AND r.status = 'queued'
                 AND r.origin = 'schedule' AND NOT EXISTS (
                     SELECT 1 FROM maintenance.schedule AS s
                     WHERE s.job = r.job AND s.next_run_at = r.scheduled_for
                 )",
        )
        .bind(worker == Worker::Corpus)
        .execute(&mut conn)
        .await?;
        Ok(Some(conn))
    }
}

impl Lease {
    pub async fn update(&mut self, progress: &str) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "UPDATE maintenance.run SET progress = $2
             WHERE id = $1 RETURNING status = 'cancelling'",
        )
        .bind(self.id)
        .bind(progress)
        .fetch_one(&mut self.connection)
        .await?)
    }

    pub async fn finish(mut self, success: bool, message: &str) -> Result<Status> {
        let mut tx = self.connection.begin().await?;
        let status: Status = sqlx::query_scalar(
            "UPDATE maintenance.run SET
                 status = CASE
                     WHEN status = 'cancelling' THEN 'cancelled'
                     WHEN $2 THEN 'succeeded' ELSE 'failed'
                 END,
                 finished_at = clock_timestamp(), progress = $3
             WHERE id = $1 RETURNING status",
        )
        .bind(self.id)
        .bind(success)
        .bind(message)
        .fetch_one(&mut *tx)
        .await?;
        schedule::advance(&mut tx, self.id, status).await?;
        tx.commit().await?;
        Ok(status)
    }
}
