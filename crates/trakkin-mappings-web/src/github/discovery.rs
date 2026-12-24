use std::{path::Path, process::Stdio, time::Duration};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use tokio::process::Command;
use trakkin_mappings_changelog::History;
use trakkin_mappings_corpus::{Commit, Corpus, GitRepository, cache_directory};
use trakkin_mappings_discovery::{Options, Progress, Report, Sink, run};
use trakkin_mappings_index::Projection;

use super::{GitHub, noreply};
use crate::{response::WebError, state::WebState};

#[derive(Clone)]
pub struct DiscoveryPublisher(pub(crate) WebState);

impl DiscoveryPublisher {
    pub async fn publish(
        &self,
        options: &Options,
        progress: impl Fn(Progress) + Send + Sync + 'static,
    ) -> Result<Report> {
        let app = &self.0;
        let github = app
            .github
            .as_ref()
            .context("Configure a GitHub App for publication")?;
        let _coordinator = app.index.coordinate().await?;
        let indexed = app.require_indexed().await.map_err(failure)?;
        let location = github.upstream.target(&indexed).map_err(failure)?;
        let cache = cache_directory()?;
        let mut remote = location.open(Some(&indexed.instance), || Ok(cache.clone()))?;
        let (status, _) = app.index.refresh(&mut remote, Projection::Delta).await?;
        let base = status.visible.context("Missing indexed revision")?;
        let snapshot = remote.resume(&base)?;
        let directory = tempfile::tempdir()?;
        let path = directory.path();
        let bot = github.publisher().await.map_err(failure)?.access;
        let corpus = checkout(path, &cache, &base, &bot.login, bot.id).await?;
        let branch = location.branch();
        let report = run(
            &app.pool,
            &app.database_url,
            snapshot,
            Sink::Publish(&corpus, &|base, commit| {
                Box::pin(push(github, path, branch, base, commit))
            }),
            options,
            progress,
        )
        .await?;
        if report.commit.is_some() {
            let (status, _) = app
                .index
                .refresh(&mut remote, Projection::Delta)
                .await
                .context("Published mappings, but the index refresh failed")?;
            let revision = status.visible.context("Missing indexed revision")?;
            let history = History::open(&location)?;
            if let Err(error) = app.changelog.record_mappings(&history, &revision).await {
                eprintln!("Could not update the changelog: {error:#}");
            }
        }
        Ok(report)
    }
}

fn failure(error: WebError) -> anyhow::Error {
    anyhow::anyhow!(error.into_message())
}

fn git(path: &Path, protocol: &str) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(path)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ALLOW_PROTOCOL", protocol)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    command
}

async fn checkout(
    path: &Path,
    cache: &Path,
    base: &Commit,
    login: &str,
    id: i64,
) -> Result<Corpus> {
    let git_dir = path.join("candidate");
    let repository = GitRepository::init_cache(&git_dir)?;
    for (key, value) in [
        ("user.name", login.to_owned()),
        ("user.email", noreply(id, login)),
    ] {
        let status = git(&git_dir, "file")
            .args(["config", "--local", key, &value])
            .status()
            .await?;
        ensure!(
            status.success(),
            "Cannot set the GitHub App commit identity"
        );
    }
    let status = git(&git_dir, "file")
        .args([
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            "--depth=1",
            "--",
        ])
        .arg(cache.canonicalize()?)
        .arg(format!("{base}:refs/heads/publish"))
        .status()
        .await?;
    ensure!(
        status.success(),
        "Cannot prepare the indexed revision for publication"
    );
    Ok(Corpus::local_inferred(repository, "refs/heads/publish")?)
}

async fn push(
    github: &GitHub,
    path: &Path,
    branch: &str,
    base: Commit,
    commit: Commit,
) -> Result<()> {
    let bot = github.publisher().await.map_err(failure)?.access;
    let header = STANDARD.encode(format!("x-access-token:{}", bot.token));
    let mut command = git(&path.join("candidate"), "https");
    command
        .env("TRAKKIN_GIT_AUTH", format!("Authorization: Basic {header}"))
        .args([
            "--config-env=http.extraHeader=TRAKKIN_GIT_AUTH",
            "-c",
            "http.followRedirects=false",
        ]);
    let remote = format!("https://github.com/{}.git", github.api.repository);
    advance(command, &remote, branch, &base, &commit).await
}

async fn advance(
    mut command: Command,
    remote: &str,
    branch: &str,
    base: &Commit,
    commit: &Commit,
) -> Result<()> {
    let target = format!("refs/heads/{branch}");
    let status = tokio::time::timeout(
        Duration::from_secs(300),
        command
            .args(["push", "--quiet", "--no-follow-tags"])
            .arg(format!("--force-with-lease={target}:{base}"))
            .args(["--", remote])
            .arg(format!("{commit}:{target}"))
            .status(),
    )
    .await
    .context("Timed out publishing the discovery commit")??;
    ensure!(
        status.success(),
        "Could not publish to {branch} at {base}. Check branch permissions and retry against the latest revision."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use trakkin_mappings_corpus::{Edit, Patch, PatchLimits};

    #[tokio::test]
    async fn publication_pushes_a_single_child_and_rejects_an_outdated_base() -> Result<()> {
        let cwd = std::env::current_dir()?;
        let cache = tempfile::tempdir_in(&cwd)?;
        let relative = cache.path().strip_prefix(&cwd)?;
        let (_, base) = crate::testing::corpus::checkout(cache.path());
        let origin = tempfile::tempdir()?;
        let remote = origin.path().join("origin");
        let repository = GitRepository::init_cache(&remote)?;
        let target = remote.to_str().unwrap();
        let status = git(cache.path(), "file")
            .args(["push", target, "main"])
            .status()
            .await?;
        assert!(status.success());
        let publish = async |title: &str| {
            let dir = tempfile::tempdir()?;
            let mut corpus = checkout(dir.path(), relative, &base, "test[bot]", 23).await?;
            let snapshot = corpus.refresh()?;
            let patch = Patch {
                edits: vec![Edit::Add {
                    text: format!("# {title}\nlibrary://episode/1 <=> example.left://item/42\n"),
                }],
            };
            let commit = corpus
                .commit_local(&snapshot, &patch, PatchLimits::default(), "data: publish")?
                .unwrap();
            advance(
                git(&dir.path().join("candidate"), "file"),
                target,
                "main",
                &base,
                &commit,
            )
            .await?;
            Ok::<_, anyhow::Error>(commit)
        };
        let head = publish("First").await?;
        assert!(publish("Second").await.is_err());
        assert_eq!(repository.head("refs/heads/main")?, head);
        Ok(())
    }
}
