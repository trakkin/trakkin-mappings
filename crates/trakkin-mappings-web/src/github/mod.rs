mod api;

use std::{env, fmt};

use anyhow::{Result, ensure};
use trakkin_web::PublicUrl;

use crate::auth::{Admins, OAuth};

pub(crate) use api::{Api, ApiError, Identity};

const API: &str = "https://api.github.com";
const REPOSITORY_VARIABLE: &str = "TRAKKIN_MAPPINGS_WEB_GITHUB_REPOSITORY";

pub(crate) struct GitHub {
    pub(crate) api: Api,
    pub(crate) oauth: OAuth,
    pub(crate) admins: Admins,
}

#[derive(Clone, Debug)]
pub(crate) struct Repository(String);

impl GitHub {
    pub(crate) fn from_env(public_url: &PublicUrl) -> Result<Option<Self>> {
        let Ok(repository) = env::var(REPOSITORY_VARIABLE) else {
            return Ok(None);
        };
        let repository = Repository::parse(&repository)?;
        Ok(Some(Self {
            api: Api::new(API, repository)?,
            oauth: OAuth::from_env(public_url)?,
            admins: Admins::from_env()?,
        }))
    }
}

impl Repository {
    pub(crate) fn parse(slug: &str) -> Result<Self> {
        ensure!(
            slug.split('/').count() == 2
                && slug.split('/').all(|part| {
                    !part.is_empty()
                        && part != "."
                        && part != ".."
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                }),
            "{REPOSITORY_VARIABLE} must be owner/repository"
        );
        Ok(Self(slug.to_ascii_lowercase()))
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}
