use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use sqlx::{Connection, PgConnection};
use tokio::{runtime::Runtime, sync::Mutex, task::JoinSet, time::timeout};
use tokio_util::sync::CancellationToken;

use crate::registry::SourceDefinition;

const LOST: &str = "Source coordination connection was lost";

tokio::task_local! { static ACTIVE: Permit; }

pub struct Coordinator<'a> {
    url: &'a str,
    runtime: Runtime,
}

pub struct SourceLock<'a> {
    runtime: &'a Runtime,
    permit: Permit,
}

#[derive(Clone)]
pub(crate) struct Permit {
    connection: Arc<Mutex<PgConnection>>,
    lost: CancellationToken,
}

impl<'a> Coordinator<'a> {
    pub fn new(url: &'a str) -> Result<Self> {
        ensure!(!url.trim().is_empty(), "Empty coordination database URL");
        Ok(Self {
            url,
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()?,
        })
    }

    pub fn try_acquire(&self, source: &SourceDefinition) -> Result<Option<SourceLock<'_>>> {
        let key = source.coordination_key();
        let acquire = async {
            let mut connection = PgConnection::connect(self.url).await?;
            let acquired: bool = sqlx::query_scalar(
                "SELECT pg_try_advisory_lock(hashtextextended('trakkin-upstream:' || $1, 0))",
            )
            .bind(key)
            .fetch_one(&mut connection)
            .await?;
            Ok::<_, anyhow::Error>(acquired.then_some(connection))
        };
        let connection = self
            .runtime
            .block_on(async { timeout(Duration::from_secs(15), acquire).await? })
            .with_context(|| format!("Acquire upstream lock for {key}"))?;
        Ok(connection.map(|connection| SourceLock {
            runtime: &self.runtime,
            permit: Permit {
                connection: Arc::new(Mutex::new(connection)),
                lost: CancellationToken::new(),
            },
        }))
    }
}

impl SourceLock<'_> {
    pub fn run<T>(
        self,
        cancel: CancellationToken,
        acquire: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        ensure!(!cancel.is_cancelled(), "Sync cancelled");
        self.runtime.block_on(self.permit.check())?;
        let permit = self.permit.clone();
        let mut monitor = JoinSet::new();
        let cancelled = cancel.clone();
        monitor.spawn_on(
            async move {
                loop {
                    tokio::select! {
                        () = cancelled.cancelled() => {
                            permit.lost.cancel();
                            break;
                        }
                        () = tokio::time::sleep(Duration::from_secs(1)) => (),
                    }
                    if permit.check().await.is_err() {
                        break;
                    }
                }
            },
            self.runtime.handle(),
        );
        let result = ACTIVE.sync_scope(self.permit.clone(), acquire);
        ensure!(!cancel.is_cancelled(), "Sync cancelled");
        self.runtime.block_on(self.permit.check())?;
        result
    }
}

impl Permit {
    pub(crate) fn current() -> Option<Self> {
        ACTIVE.try_with(Clone::clone).ok()
    }

    pub(crate) async fn check(&self) -> Result<()> {
        let mut connection = self.connection.lock().await;
        ensure!(!self.lost.is_cancelled(), LOST);
        if !matches!(
            timeout(Duration::from_secs(5), connection.ping()).await,
            Ok(Ok(()))
        ) {
            self.lost.cancel();
            anyhow::bail!(LOST);
        }
        Ok(())
    }

    pub(crate) async fn lost(&self) -> anyhow::Error {
        self.lost.cancelled().await;
        anyhow::anyhow!(LOST)
    }
}

pub(crate) fn check() -> Result<()> {
    if let Ok(lost) = ACTIVE.try_with(|permit| permit.lost.is_cancelled()) {
        ensure!(!lost, LOST);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{net::TcpListener, time::Instant};

    use super::*;
    use crate::{
        http::Http,
        testing::{Database, fixture::source},
    };

    #[test]
    fn matching_keys_exclude_other_sessions_and_unrelated_sources_can_proceed() -> Result<()> {
        let database = Database::start();
        let url = database.url.as_str();
        let first = Coordinator::new(url)?;
        let second = Coordinator::new(url)?;
        let left = source("example.left");
        let right = source("example.right");
        let alias = SourceDefinition {
            coordination_key: Some(left.namespace),
            ..source("example.alias")
        };
        let lock = first.try_acquire(&left)?.unwrap();
        assert!(second.try_acquire(&left)?.is_none());
        assert!(second.try_acquire(&alias)?.is_none());
        let independent = second.try_acquire(&right)?.unwrap();
        let result: Result<()> = lock.run(CancellationToken::new(), || {
            anyhow::bail!("upstream failed")
        });
        assert_eq!(result.unwrap_err().to_string(), "upstream failed");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(lock) = second.try_acquire(&alias)? {
                lock.run(CancellationToken::new(), || Ok(()))?;
                break;
            }
            assert!(Instant::now() < deadline);
        }
        assert!(first.try_acquire(&right)?.is_none());
        drop(independent);
        Ok(())
    }

    #[test]
    fn losing_the_session_stops_http_even_before_the_next_heartbeat() -> Result<()> {
        let database = Database::start();
        let url = database.url.as_str();
        let coordinator = Coordinator::new(url)?;
        let source = source("example.left");
        let lock = coordinator.try_acquire(&source)?.unwrap();
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let address = format!("http://{}", listener.local_addr()?);
        let pid: i32 = coordinator.runtime.block_on(async {
            sqlx::query_scalar("SELECT pg_backend_pid()")
                .fetch_one(&mut *lock.permit.connection.lock().await)
                .await
        })?;
        let result = lock.run(CancellationToken::new(), || {
            let http = Http::new(Duration::ZERO)?;
            coordinator.runtime.block_on(async {
                let mut control = PgConnection::connect(url).await?;
                let terminated: bool = sqlx::query_scalar("SELECT pg_terminate_backend($1, 5000)")
                    .bind(pid)
                    .fetch_one(&mut control)
                    .await?;
                ensure!(terminated, "coordination backend still running");
                Ok::<_, anyhow::Error>(())
            })?;
            let error = http.json("test", http.client.get(address)).unwrap_err();
            assert_eq!(error.to_string(), LOST);
            assert_eq!(http.requests.used(), 0);
            Ok(())
        });
        assert_eq!(result.unwrap_err().to_string(), LOST);
        assert!(listener.accept().is_err());
        assert!(coordinator.try_acquire(&source)?.is_some());
        Ok(())
    }
}
