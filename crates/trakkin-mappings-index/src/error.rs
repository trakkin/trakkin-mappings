use crate::Location;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error(transparent)]
    Corpus(#[from] trakkin_mappings_corpus::Error),
    #[error("invalid corpus: {0}")]
    Invalid(String),
    #[error("corpus resource limit exceeded: {0}")]
    Limit(&'static str),
    #[error("corpus requires explicit rebuild: {0}")]
    Rebuild(&'static str),
    #[error("logical patch conflict: {0}")]
    Conflict(String),
    #[error("the index does not follow a corpus yet")]
    Unbound,
    #[error("the index follows {recorded}, not {requested}")]
    Relocated {
        recorded: Location,
        requested: Location,
    },
}

pub type Result<T> = std::result::Result<T, Error>;
