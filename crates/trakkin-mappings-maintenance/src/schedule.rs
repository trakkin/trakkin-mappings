use std::str::FromStr;

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use croner::{
    Cron,
    parser::{CronParser, Seconds, Year},
};
use sqlx::PgConnection;

use super::{Job, Origin, Queue, Status};

#[derive(Clone)]
pub struct Schedule(Box<Cron>);

impl FromStr for Schedule {
    type Err = anyhow::Error;

    fn from_str(expression: &str) -> Result<Self> {
        ensure!(
            expression.len() <= 256 && expression.split_whitespace().count() == 5,
            "Expected five fields: minute hour day month weekday"
        );
        let cron = CronParser::builder()
            .seconds(Seconds::Disallowed)
            .year(Year::Disallowed)
            .dom_and_dow(false)
            .build()
            .parse(expression)?;
        let schedule = Self(Box::new(cron));
        schedule.next(Utc::now())?;
        Ok(schedule)
    }
}

impl Schedule {
    pub(crate) fn next(&self, after: DateTime<Utc>) -> Result<DateTime<Utc>> {
        self.0
            .find_next_occurrence(&after, false)
            .context("Cron schedule has no next occurrence")
    }
}

impl Queue {
    pub async fn configure(
        &self,
        schedules: &[(Job, Option<Schedule>)],
        now: DateTime<Utc>,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        for (job, schedule) in schedules {
            if let Some(schedule) = schedule {
                sqlx::query(
                    "INSERT INTO maintenance.schedule (job, expression, next_run_at)
                     VALUES ($1, $2, $3)
                     ON CONFLICT (job) DO UPDATE
                         SET
                             expression = excluded.expression,
                             next_run_at = excluded.next_run_at,
                             retry_at = NULL
                         WHERE maintenance.schedule.expression <> excluded.expression",
                )
                .bind(job)
                .bind(schedule.0.as_str())
                .bind(schedule.next(now)?)
                .execute(&mut *tx)
                .await?;
            } else {
                sqlx::query("DELETE FROM maintenance.schedule WHERE job = $1")
                    .bind(job)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn tick(&self) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let due: Vec<(Job, DateTime<Utc>)> = sqlx::query_as(
            "SELECT job, next_run_at FROM maintenance.schedule AS s
             WHERE
                 coalesce(retry_at, next_run_at) <= now()
                 AND NOT EXISTS (
                     SELECT 1 FROM maintenance.run AS r
                     WHERE r.job = s.job AND r.finished_at IS NULL
                 )
             ORDER BY job = 'discovery'
             FOR UPDATE SKIP LOCKED",
        )
        .fetch_all(&mut *tx)
        .await?;
        for (job, at) in due {
            Self::insert(&mut tx, job, None, Origin::Schedule, Some(at)).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

pub(super) async fn advance(conn: &mut PgConnection, id: i64, status: Status) -> Result<()> {
    let current: Option<(Job, String)> = sqlx::query_as(
        "SELECT s.job, s.expression FROM maintenance.schedule AS s
         INNER JOIN
             maintenance.run AS r
             ON s.job = r.job
         WHERE
             r.id = $1 AND r.source IS NULL AND (
                 s.next_run_at = r.scheduled_for
                 OR (s.retry_at IS NOT NULL AND r.origin = 'admin')
             )
         FOR UPDATE OF s",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some((job, expression)) = current {
        if status == Status::Failed {
            sqlx::query(
                "UPDATE maintenance.schedule SET retry_at = now() + interval '5 minutes'
                 WHERE job = $1",
            )
            .bind(job)
            .execute(&mut *conn)
            .await?;
        } else {
            let next = expression.parse::<Schedule>()?.next(Utc::now())?;
            sqlx::query(
                "UPDATE maintenance.schedule SET next_run_at = $2, retry_at = NULL WHERE job = $1",
            )
            .bind(job)
            .bind(next)
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(())
}
