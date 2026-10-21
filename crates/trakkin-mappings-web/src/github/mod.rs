mod api;

use std::env;

use anyhow::Result;
use trakkin_web::PublicUrl;

use crate::auth::OAuth;

pub(crate) use api::{Api, Identity};

pub(crate) struct GitHub {
    pub(crate) api: Api,
    pub(crate) oauth: OAuth,
}

impl GitHub {
    pub(crate) fn from_env(public_url: &PublicUrl) -> Result<Option<Self>> {
        if env::var_os("TRAKKIN_MAPPINGS_WEB_GITHUB_CLIENT_ID").is_none() {
            return Ok(None);
        }
        Ok(Some(Self {
            api: Api::new()?,
            oauth: OAuth::from_env(public_url)?,
        }))
    }
}
