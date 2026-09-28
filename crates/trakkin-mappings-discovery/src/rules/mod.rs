pub(crate) mod engine;

use std::{str::FromStr, sync::Arc};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use trakkin_mappings_language::Identifier;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Tier {
    Commit,
    Propose,
}

#[derive(Debug)]
pub(crate) struct Rule {
    pub name: Identifier,
    pub query: &'static str,
    pub priority: i64,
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
    pub fn all() -> [Arc<Self>; 2] {
        [
            Self::new(
                "identifier",
                include_str!("../../generic/identifier.sql"),
                100,
            ),
            Self::new("match", include_str!("../../generic/match.sql"), 60),
        ]
    }

    fn new(name: &str, query: &'static str, priority: i64) -> Arc<Self> {
        Arc::new(Self {
            name: name.parse().expect("valid rule name"),
            query,
            priority,
        })
    }
}
