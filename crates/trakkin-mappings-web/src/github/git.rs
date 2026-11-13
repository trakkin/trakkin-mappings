use reqwest::Method;
use serde_json::{Value, json};

use super::{Publisher, oid};
use crate::{
    publication::PatchFile,
    response::{WebError, WebResult},
};

pub(crate) fn noreply(id: i64, login: &str) -> String {
    format!("{id}+{login}@users.noreply.github.com")
}

fn identity(id: i64, login: &str) -> Value {
    json!({"name": login, "email": noreply(id, login)})
}

impl Publisher<'_> {
    pub(crate) async fn commit(
        &self,
        tree: &str,
        files: &[PatchFile],
        parent: &str,
        account: i64,
        login: &str,
        message: &str,
    ) -> WebResult<String> {
        let entries = files
            .iter()
            .map(|file| {
                let mut entry = json!({"path": file.path, "mode": "100644", "type": "blob"});
                match &file.after {
                    Some(text) => entry["content"] = json!(text),
                    None => entry["sha"] = Value::Null,
                }
                entry
            })
            .collect::<Vec<_>>();
        let created = self
            .repo(
                Method::POST,
                "git/trees",
                Some(&json!({"base_tree": tree, "tree": entries})),
            )
            .await?;
        let sha = oid(&created["sha"])?;
        let commit = self
            .repo(
                Method::POST,
                "git/commits",
                Some(&json!({
                    "message": message,
                    "tree": sha,
                    "parents": [parent],
                    "author": identity(account, login),
                    "committer": identity(self.access.id, &self.access.login),
                })),
            )
            .await?;
        oid(&commit["sha"])
    }

    async fn branch_head(&self, branch: &str) -> WebResult<Option<String>> {
        let path = format!("/repos/{}/git/ref/heads/{branch}", self.api.repository);
        self.api
            .get(&path, &self.access.token)
            .await?
            .map(|reference| oid(&reference["object"]["sha"]))
            .transpose()
    }

    pub(super) async fn ensure_branch(&self, branch: &str, commit: &str) -> WebResult<()> {
        if let Some(head) = self.branch_head(branch).await? {
            if head != commit {
                return Err(WebError::conflict(
                    "The contribution branch has changed on GitHub.",
                ));
            }
        } else {
            self.repo(
                Method::POST,
                "git/refs",
                Some(&json!({"ref": format!("refs/heads/{branch}"), "sha": commit})),
            )
            .await?;
        }
        Ok(())
    }

    pub(crate) async fn advance(&self, branch: &str, commit: &str) -> WebResult<()> {
        let result = self
            .repo(
                Method::PATCH,
                &format!("git/refs/heads/{branch}"),
                Some(&json!({"sha": commit, "force": false})),
            )
            .await;
        match result {
            Ok(_) => Ok(()),
            Err(_) if self.branch_head(branch).await?.as_deref() == Some(commit) => Ok(()),
            Err(error) => Err(error),
        }
    }
}
