use reqwest::Method;
use serde::Serialize;
use serde_json::json;

use super::{ApiError, Publisher, oid, string};
use crate::response::{WebError, WebResult};

const QUERY: &str = r#"
query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      state reviewDecision headRefOid headRefName baseRefName
      headRepository { nameWithOwner }
    }
  }
}"#;

#[derive(Clone, Copy, Serialize, sqlx::Type, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "mappings_web.pull_status", rename_all = "snake_case")]
pub(crate) enum PullStatus {
    Opening,
    Open,
    Approved,
    ChangesRequested,
    Changed,
    Closed,
    Merged,
}

pub(crate) struct Pull {
    pub(crate) status: PullStatus,
    pub(crate) head: String,
    pub(crate) branch: String,
    pub(crate) base: String,
    pub(crate) local: bool,
}

impl PullStatus {
    pub(crate) fn closed(self) -> bool {
        matches!(self, Self::Merged | Self::Closed)
    }
}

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
            || pull["user"]["id"] != self.bot_id()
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

    pub(crate) async fn close(&self, number: i64) -> WebResult<()> {
        self.repo(
            Method::PATCH,
            &format!("pulls/{number}"),
            Some(&json!({"state": "closed"})),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn pull(&self, number: i64) -> WebResult<Pull> {
        let (owner, name) = self.api.repository.parts();
        let response = self
            .api
            .required(
                Method::POST,
                "/graphql",
                &self.access.token,
                Some(&json!({
                    "query": QUERY,
                    "variables": {"owner": owner, "name": name, "number": number},
                })),
            )
            .await?;
        if !response["errors"].is_null() {
            return Err(WebError::unavailable(
                "GitHub could not load the pull request.",
            ));
        }
        let pull = &response["data"]["repository"]["pullRequest"];
        let status = match string(&pull["state"])? {
            "MERGED" => PullStatus::Merged,
            "CLOSED" => PullStatus::Closed,
            "OPEN" => match pull["reviewDecision"].as_str() {
                Some("APPROVED") => PullStatus::Approved,
                Some("CHANGES_REQUESTED") => PullStatus::ChangesRequested,
                _ => PullStatus::Open,
            },
            _ => return Err(ApiError::Unreadable.into()),
        };
        Ok(Pull {
            status,
            head: oid(&pull["headRefOid"])?,
            branch: string(&pull["headRefName"])?.into(),
            base: string(&pull["baseRefName"])?.into(),
            local: pull["headRepository"]["nameWithOwner"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(self.api.repository.as_str())),
        })
    }
}
