use anyhow::Result;

use super::{
    Record,
    session::{Session, Transaction},
};

pub struct ObservationReader<'a>(Transaction<'a>);

pub fn with_observations<T>(
    url: &str,
    read: impl FnOnce(&mut ObservationReader<'_>) -> Result<T>,
) -> Result<T> {
    let mut client = Session::read_only(url)?;
    let mut reader = ObservationReader(client.snapshot()?);
    let result = read(&mut reader)?;
    reader.0.commit()?;
    Ok(result)
}

impl ObservationReader<'_> {
    pub fn get(&mut self, source: &str, key: &str) -> Result<Option<Record>> {
        self.0
            .query_opt(
                "SELECT key, revision, hash, deleted, payload, metadata FROM ingestion.records
                 WHERE source = $1 AND key = $2",
                &[&source, &key],
            )?
            .map(|row| Record::read(&row))
            .transpose()
    }
}
