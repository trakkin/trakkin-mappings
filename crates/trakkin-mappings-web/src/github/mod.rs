mod api;

use std::{env, fmt};

use anyhow::{Result, ensure};
use trakkin_mappings_corpus::Location;
use trakkin_web::PublicUrl;

use crate::{
    auth::{Admins, OAuth},
    publication::Upstream,
};

pub(crate) use api::{Api, ApiError, Identity};

const API: &str = "https://api.github.com";
const REPOSITORY_VARIABLE: &str = "TRAKKIN_MAPPINGS_WEB_GITHUB_REPOSITORY";

pub(crate) struct GitHub {
    pub(crate) api: Api,
    pub(crate) oauth: OAuth,
    pub(crate) upstream: Upstream,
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
            api: Api::new(API, repository.clone())?,
            oauth: OAuth::from_env(public_url)?,
            upstream: Upstream::new(repository)?,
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

    pub(crate) fn matches_location(&self, location: &Location) -> bool {
        let Ok(url) = url::Url::parse(location.repository()) else {
            return false;
        };
        let path = url.path().trim_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path);
        url.scheme() == "https"
            && url.host_str() == Some("github.com")
            && url.port().is_none()
            && path.eq_ignore_ascii_case(&self.0)
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_its_own_github_location_only() {
        let repository = Repository::parse("Trakkin/Trakkin-Mappings-Video").unwrap();
        assert_eq!(repository.to_string(), "trakkin/trakkin-mappings-video");
        let matches = |url: &str| repository.matches_location(&Location::new(url, "main").unwrap());
        assert!(matches(
            "https://github.com/trakkin/trakkin-mappings-video.git"
        ));
        assert!(matches("https://github.com/trakkin/trakkin-mappings-video"));
        assert!(matches(
            "https://GitHub.com/Trakkin/Trakkin-Mappings-Video.git/"
        ));
        assert!(!matches(
            "https://github.com/trakkin/trakkin-mappings-print.git"
        ));
        assert!(!matches(
            "https://github.com/fork/trakkin-mappings-video.git"
        ));
        assert!(!matches(
            "https://github.com:8443/trakkin/trakkin-mappings-video.git"
        ));
        assert!(!matches(
            "https://gitlab.com/trakkin/trakkin-mappings-video.git"
        ));
        let local = tempfile::tempdir().unwrap();
        assert!(!matches(local.path().to_str().unwrap()));
    }
}
