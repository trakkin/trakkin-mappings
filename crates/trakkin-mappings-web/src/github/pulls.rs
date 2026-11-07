use reqwest::Method;
use serde_json::json;

use super::{ApiError, Publisher, string};
use crate::response::{WebError, WebResult};

impl Publisher<'_> {
    pub(crate) async fn open_pull(
        &self,
        branch: &str,
        base: &str,
        commit: &str,
        title: &str,
        login: &str,
    ) -> WebResult<i64> {
        let repository = &self.api.repository;
        let (owner, _) = repository.parts();
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("state", "all")
            .append_pair("head", &format!("{owner}:{branch}"))
            .finish();
        let pulls = self
            .repo(Method::GET, &format!("pulls?{query}"), None)
            .await?;
        let existing = pulls.as_array().ok_or(ApiError::Unreadable)?;
        let pull = match existing.as_slice() {
            [] => {
                self.ensure_branch(branch, commit).await?;
                let body = format!(
                    "Submitted by @{login} via Trakkin Mappings.\n\nPreserve the contributor's commit when merging."
                );
                self.repo(
                    Method::POST,
                    "pulls",
                    Some(&json!({
                        "head": branch, "base": base, "title": title, "body": body,
                    })),
                )
                .await?
            }
            [pull] => pull.clone(),
            _ => {
                return Err(WebError::conflict(
                    "Multiple pull requests use this branch.",
                ));
            }
        };
        if pull["head"]["ref"] != branch
            || pull["head"]["sha"] != commit
            || pull["base"]["ref"] != base
            || !string(&pull["head"]["repo"]["full_name"])?
                .eq_ignore_ascii_case(repository.as_str())
            || pull["user"]["id"] != self.access.id
        {
            return Err(WebError::conflict(
                "GitHub returned a different pull request.",
            ));
        }
        Ok(pull["number"]
            .as_i64()
            .filter(|n| *n > 0)
            .ok_or(ApiError::Unreadable)?)
    }
}
