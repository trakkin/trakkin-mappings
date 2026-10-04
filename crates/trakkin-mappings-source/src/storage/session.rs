use std::time::Duration;

use anyhow::{Context, Result};
use sqlx::{
    Arguments, Connection, Encode, Postgres, Type,
    postgres::{PgArguments, PgConnection, PgRow},
};
use tokio::runtime::{Builder, Runtime};

use super::{Record, payloads::Decoders};

pub(crate) trait Parameter<'q> {
    fn encode(&'q self, arguments: &mut PgArguments) -> Result<()>;
}

pub(crate) struct Session {
    connection: PgConnection,
    runtime: Runtime,
    decoders: Decoders,
}

pub(crate) struct Transaction<'a> {
    connection: sqlx::Transaction<'a, Postgres>,
    runtime: &'a Runtime,
    decoders: &'a mut Decoders,
}

impl<'q, T: 'q> Parameter<'q> for T
where
    &'q T: Encode<'q, Postgres> + Type<Postgres>,
{
    fn encode(&'q self, arguments: &mut PgArguments) -> Result<()> {
        arguments.add(self).map_err(|error| anyhow::anyhow!(error))
    }
}

pub(super) fn arguments<'q>(params: &[&'q dyn Parameter<'q>]) -> Result<PgArguments> {
    let mut arguments = PgArguments::default();
    for param in params {
        param.encode(&mut arguments)?;
    }
    Ok(arguments)
}

macro_rules! queries {
    ($($deref:tt)*) => {
        pub(super) fn record(&mut self, row: PgRow) -> Result<Record> {
            self.decoders.record(row, &mut self.connection, &self.runtime)
        }

        pub(crate) fn query<'q>(&mut self, sql: &'static str, params: &[&'q dyn Parameter<'q>]) -> Result<Vec<PgRow>> {
            Ok(self.runtime.block_on(
                sqlx::query_with(sql, arguments(params)?).fetch_all(&mut $($deref)* self.connection),
            )?)
        }

        pub(super) fn query_opt<'q>(
            &mut self,
            sql: &'static str,
            params: &[&'q dyn Parameter<'q>],
        ) -> Result<Option<PgRow>> {
            Ok(self.runtime.block_on(
                sqlx::query_with(sql, arguments(params)?).fetch_optional(&mut $($deref)* self.connection),
            )?)
        }

        pub(crate) fn query_one<'q>(&mut self, sql: &'static str, params: &[&'q dyn Parameter<'q>]) -> Result<PgRow> {
            Ok(self.runtime.block_on(
                sqlx::query_with(sql, arguments(params)?).fetch_one(&mut $($deref)* self.connection),
            )?)
        }

        pub(crate) fn execute<'q>(&mut self, sql: &'static str, params: &[&'q dyn Parameter<'q>]) -> Result<u64> {
            Ok(self
                .runtime
                .block_on(sqlx::query_with(sql, arguments(params)?).execute(&mut $($deref)* self.connection))?
                .rows_affected())
        }
    };
}

impl Session {
    pub(super) fn connect(url: &str) -> Result<Self> {
        let mut session = Self::open(url, Duration::from_secs(15))?;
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

    pub(super) fn read_only(url: &str) -> Result<Self> {
        let mut session = Self::open(url, Duration::from_secs(3))?;
        session.batch_execute(
            "SET application_name = 'trakkin-mappings-preview'; SET default_transaction_read_only = on; SET statement_timeout = '2s'",
        )?;
        Ok(session)
    }

    pub(super) fn projector(url: &str) -> Result<Self> {
        let mut session = Self::open(url, Duration::from_secs(3))?;
        session.batch_execute(
            "SET application_name = 'trakkin-mappings-projector'; SET lock_timeout = '1s'; SET statement_timeout = '3s'",
        )?;
        Ok(session)
    }

    fn open(url: &str, timeout: Duration) -> Result<Self> {
        let runtime = Builder::new_current_thread().enable_all().build()?;
        let connection = runtime
            .block_on(async {
                Ok::<_, anyhow::Error>(
                    tokio::time::timeout(timeout, PgConnection::connect(url)).await??,
                )
            })
            .context("Connect to ingestion PostgreSQL")?;
        Ok(Self {
            runtime,
            connection,
            decoders: Decoders::default(),
        })
    }

    pub(super) fn batch_execute(&mut self, sql: &'static str) -> Result<()> {
        self.runtime
            .block_on(sqlx::raw_sql(sql).execute(&mut self.connection))?;
        Ok(())
    }

    pub(crate) fn transaction(&mut self) -> Result<Transaction<'_>> {
        self.begin_with("BEGIN")
    }

    pub(super) fn snapshot(&mut self, read_only: bool) -> Result<Transaction<'_>> {
        self.begin_with(if read_only {
            "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY"
        } else {
            "BEGIN ISOLATION LEVEL REPEATABLE READ"
        })
    }

    fn begin_with(&mut self, sql: &'static str) -> Result<Transaction<'_>> {
        let connection = self.runtime.block_on(self.connection.begin_with(sql))?;
        Ok(Transaction {
            connection,
            runtime: &self.runtime,
            decoders: &mut self.decoders,
        })
    }

    queries!();
}

impl Transaction<'_> {
    queries!(*);

    pub(super) fn parts(&mut self) -> (&mut PgConnection, &Runtime, &mut Decoders) {
        (&mut self.connection, self.runtime, self.decoders)
    }

    pub(crate) fn commit(self) -> Result<()> {
        self.runtime.block_on(self.connection.commit())?;
        Ok(())
    }
}
