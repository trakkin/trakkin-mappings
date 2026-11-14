use std::{collections::BTreeSet, env, fmt};

use anyhow::{Context, Result};
use serde_json::Value;

#[derive(
    Clone,
    Copy,
    Debug,
    Eq,
    PartialEq,
    Ord,
    PartialOrd,
    serde::Serialize,
    sqlx::Type,
    utoipa::ToSchema,
)]
#[sqlx(type_name = "mappings_web.role", rename_all = "lowercase")]
pub(crate) enum Role {
    Contributor,
    Maintainer,
    Admin,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Permission {
    Review,
    Administer,
}

#[derive(Debug)]
pub(crate) enum Admins {
    Repository,
    Configured(BTreeSet<i64>),
}

impl Role {
    pub(crate) fn from_permissions(permissions: &Value) -> Self {
        if permissions["admin"] == true {
            Self::Admin
        } else if permissions["maintain"] == true || permissions["push"] == true {
            Self::Maintainer
        } else {
            Self::Contributor
        }
    }

    pub(crate) fn grants(self, permission: Permission) -> bool {
        match permission {
            Permission::Review => self >= Self::Maintainer,
            Permission::Administer => self == Self::Admin,
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Contributor => "Contributor",
            Self::Maintainer => "Maintainer",
            Self::Admin => "Admin",
        })
    }
}

impl Admins {
    const VARIABLE: &str = "TRAKKIN_MAPPINGS_WEB_ADMINS";

    pub(crate) fn from_env() -> Result<Self> {
        Self::parse(&env::var(Self::VARIABLE).unwrap_or_default())
    }

    pub(crate) fn parse(value: &str) -> Result<Self> {
        let admins = value
            .split(',')
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(|id| {
                id.parse::<i64>()
                    .ok()
                    .filter(|&id| id > 0)
                    .with_context(|| format!("{} must list GitHub account IDs", Self::VARIABLE))
            })
            .collect::<Result<BTreeSet<_>>>()?;
        Ok(if admins.is_empty() {
            Self::Repository
        } else {
            Self::Configured(admins)
        })
    }

    pub(crate) fn apply(&self, account: i64, repository: Role) -> Role {
        match self {
            Self::Repository => repository,
            Self::Configured(admins) if admins.contains(&account) => Role::Admin,
            Self::Configured(_) => repository.min(Role::Maintainer),
        }
    }
}

impl fmt::Display for Admins {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Repository => formatter.write_str("repository admins on GitHub"),
            Self::Configured(_) => write!(formatter, "the accounts listed in {}", Self::VARIABLE),
        }
    }
}
