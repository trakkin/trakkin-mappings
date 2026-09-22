use std::time::Duration;

use anyhow::{Context, Result};
use sqlx::{
    Arguments, Connection, Encode, Postgres, Type,
    postgres::{PgArguments, PgConnection, PgRow},
};
use tokio::runtime::{Builder, Runtime};

pub(crate) trait Parameter<'q> {
    fn encode(&'q self, arguments: &mut PgArguments) -> Result<()>;
}

pub(crate) struct Session {
    connection: PgConnection,
    runtime: Runtime,
}

pub(crate) struct Transaction<'a> {
    connection: sqlx::Transaction<'a, Postgres>,
    runtime: &'a Runtime,
}

impl<'q, T: 'q> Parameter<'q> for T
where
    &'q T: Encode<'q, Postgres> + Type<Postgres>,
{
    fn encode(&'q self, arguments: &mut PgArguments) -> Result<()> {
        arguments.add(self).map_err(|error| anyhow::anyhow!(error))
    }
}

fn arguments<'q>(params: &[&'q dyn Parameter<'q>]) -> Result<PgArguments> {
    let mut arguments = PgArguments::default();
    for param in params {
        param.encode(&mut arguments)?;
    }
    Ok(arguments)
}

impl Session {
    pub(super) fn connect(url: &str) -> Result<Self> {
        let runtime = Builder::new_current_thread().enable_all().build()?;
        let connection = runtime
            .block_on(async {
                Ok::<_, anyhow::Error>(
                    tokio::time::timeout(Duration::from_secs(15), PgConnection::connect(url))
                        .await??,
                )
            })
            .context("Connect to ingestion PostgreSQL")?;
        let mut session = Self {
            runtime,
            connection,
        };
        session.batch_execute(
            "SET application_name = 'trakkin-mappings-source'; SET lock_timeout = '10s'; SET idle_in_transaction_session_timeout = '60s'",
        ).context("Configure ingestion PostgreSQL session")?;
        session
            .runtime
            .block_on(sqlx::migrate!().run(&mut session.connection))
            .context("Migrate ingestion PostgreSQL")?;
        session.batch_execute("SET statement_timeout = '120s'")?;
        Ok(session)
    }

    pub(super) fn batch_execute(&mut self, sql: &'static str) -> Result<()> {
        self.runtime
            .block_on(sqlx::raw_sql(sql).execute(&mut self.connection))?;
        Ok(())
    }

    pub(crate) fn transaction(&mut self) -> Result<Transaction<'_>> {
        let connection = self.runtime.block_on(self.connection.begin())?;
        Ok(Transaction {
            connection,
            runtime: &self.runtime,
        })
    }

    pub(super) fn query<'q>(
        &mut self,
        sql: &'static str,
        params: &[&'q dyn Parameter<'q>],
    ) -> Result<Vec<PgRow>> {
        Ok(self
            .runtime
            .block_on(sqlx::query_with(sql, arguments(params)?).fetch_all(&mut self.connection))?)
    }

    pub(super) fn query_opt<'q>(
        &mut self,
        sql: &'static str,
        params: &[&'q dyn Parameter<'q>],
    ) -> Result<Option<PgRow>> {
        Ok(self.runtime.block_on(
            sqlx::query_with(sql, arguments(params)?).fetch_optional(&mut self.connection),
        )?)
    }

    pub(super) fn query_one<'q>(
        &mut self,
        sql: &'static str,
        params: &[&'q dyn Parameter<'q>],
    ) -> Result<PgRow> {
        Ok(self
            .runtime
            .block_on(sqlx::query_with(sql, arguments(params)?).fetch_one(&mut self.connection))?)
    }
}

impl Transaction<'_> {
    pub(crate) fn execute<'q>(
        &mut self,
        sql: &'static str,
        params: &[&'q dyn Parameter<'q>],
    ) -> Result<u64> {
        Ok(self
            .runtime
            .block_on(sqlx::query_with(sql, arguments(params)?).execute(&mut *self.connection))?
            .rows_affected())
    }

    pub(crate) fn commit(self) -> Result<()> {
        self.runtime.block_on(self.connection.commit())?;
        Ok(())
    }
}
