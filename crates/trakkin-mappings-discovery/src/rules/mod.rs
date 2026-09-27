pub(crate) mod engine;

use std::str::FromStr;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use trakkin_mappings_language::Identifier;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Commit,
    Propose,
}

#[derive(Debug)]
pub(crate) struct Rule {
    pub name: Identifier,
    pub query: &'static str,
}

impl FromStr for Tier {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "commit" => Ok(Self::Commit),
            "propose" => Ok(Self::Propose),
            _ => bail!("invalid discovery tier {value:?}, expected commit or propose"),
        }
    }
}

impl Rule {
    pub fn all() -> [Self; 2] {
        [
            Self::new("identifier", include_str!("../../generic/identifier.sql")),
            Self::new("match", include_str!("../../generic/match.sql")),
        ]
    }

    fn new(name: &str, query: &'static str) -> Self {
        Self {
            name: name.parse().expect("valid rule name"),
            query,
        }
    }
}
