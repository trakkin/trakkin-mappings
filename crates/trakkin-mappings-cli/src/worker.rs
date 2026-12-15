mod progress;

pub use progress::Progress;

use std::time::Duration;

use anyhow::{Context, Result};
use sqlx::postgres::PgPoolOptions;
use tokio::time;
use trakkin_mappings_maintenance::{Job, Lease, Queue, Status, Worker};
use trakkin_mappings_source::registry;

pub async fn connect(url: &str) -> Result<Queue> {
    let pool = PgPoolOptions::new().max_connections(4).connect(url).await?;
    trakkin_mappings_maintenance::install(&pool).await?;
    Ok(Queue::new(pool))
}

pub async fn run(
    queue: &Queue,
    execute: impl FnOnce(Job, Option<&str>, &Progress) -> Result<()> + Clone + Send + 'static,
) {
    tokio::join!(
        work(queue, Worker::Corpus, execute.clone()),
        work(queue, Worker::Catalog, execute),
    );
}

async fn work(
    queue: &Queue,
    worker: Worker,
    execute: impl FnOnce(Job, Option<&str>, &Progress) -> Result<()> + Clone + Send + 'static,
) {
    loop {
        match queue.claim(worker).await {
            Ok(Some(lease)) => {
                let job = lease.job;
                let source = lease.source.clone();
                let execute = execute.clone();
                let id = lease.id;
                match perform(lease, move |progress| {
                    execute(job, source.as_deref(), &progress)
                })
                .await
                {
                    Ok(Some(())) => (),
                    Ok(None) => eprintln!("Job {id} cancelled"),
                    Err(error) => eprintln!("Job {id} failed: {error:#}"),
                }
                continue;
            }
            Ok(None) => (),
            Err(error) => eprintln!("Could not claim maintenance job: {error:#}"),
        }
        time::sleep(Duration::from_secs(1)).await;
    }
}

pub(crate) async fn perform<T: Send + 'static>(
    mut lease: Lease,
    work: impl FnOnce(Progress) -> Result<T> + Send + 'static,
) -> Result<Option<T>> {
    eprintln!("Starting {:?} job {}", lease.job, lease.id);
    let progress = Progress::new(lease.id);
    let _guard = progress.cancel.clone().drop_guard();
    let tracker = progress.clone();
    let mut task = registry::blocking(move || work(tracker));
    let mut interval = time::interval(Duration::from_secs(1));
    let result = loop {
        tokio::select! {
            result = &mut task => break result.context("Maintenance worker stopped").and_then(|result| result),
            _ = interval.tick() => {
                let message = progress.message();
                match lease.update(&message).await {
                    Ok(true) => progress.cancel.cancel(),
                    Ok(false) => (),
                    Err(error) => {
                        progress.cancel.cancel();
                        let _ = task.await;
                        return Err(error);
                    }
                }
            }
        }
    };
    let message = if result.is_err() && !progress.cancel.is_cancelled() {
        format!("See runner logs for job {}", lease.id)
    } else {
        progress.message()
    };
    let status = lease.finish(result.is_ok(), &message).await?;
    if status == Status::Cancelled {
        return Ok(None);
    }
    result.map(Some)
}
