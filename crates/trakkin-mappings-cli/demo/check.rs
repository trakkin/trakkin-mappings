use std::{net::SocketAddr, time::Duration};

use anyhow::{Context, Result, ensure};
use reqwest::{Client, header, redirect};
use trakkin_fixtures::Size;

use super::{Args, run};

#[test]
#[ignore = "exercises the demo across restarts with embedded PostgreSQL"]
fn pull_requests_survive_restart() -> Result<()> {
    let parent = tempfile::tempdir()?;
    let mut args = Args::default();
    args.options.size = Some(Size::Tiny);
    run(parent.path(), args, web)?;
    run(
        parent.path(),
        Args {
            advance: true,
            ..Default::default()
        },
        web,
    )
}

async fn web(address: SocketAddr) -> Result<()> {
    let client = Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()?;
    let origin = format!("http://{address}");
    let public =
        std::env::var("TRAKKIN_MAPPINGS_WEB_PUBLIC_URL").unwrap_or_else(|_| origin.clone());
    let root = reqwest::Url::parse(&format!("{}/", public.trim_end_matches('/')))?;
    let local = format!("{origin}{}", root.path());
    let index = client.get(&local).send().await?;
    ensure!(
        index.status().is_success(),
        "Unable to load the demo catalog"
    );
    let mut url = root.join("login")?;
    let mut cookies = vec![];
    for next in [
        "login/oauth/authorize",
        "auth/github/callback",
        "contribute",
    ] {
        let path = url
            .as_str()
            .strip_prefix(root.as_str())
            .context("Redirect escaped the public URL")?;
        let response = client
            .get(format!("{local}{path}"))
            .header(header::COOKIE, cookies.join("; "))
            .send()
            .await?
            .error_for_status()?;
        for cookie in response.headers().get_all(header::SET_COOKIE) {
            if let Some((pair, _)) = cookie.to_str()?.split_once(';') {
                cookies.push(pair.to_owned());
            }
        }
        let location = response
            .headers()
            .get(header::LOCATION)
            .context("Missing OAuth redirect")?;
        url = url.join(location.to_str()?)?;
        let expected = root.join(next)?;
        ensure!(
            url.origin() == expected.origin() && url.path() == expected.path(),
            "Unexpected sign-in redirect"
        );
    }
    let session = cookies.join("; ");
    let get = async |path: &str| -> Result<serde_json::Value> {
        Ok(client
            .get(format!("{local}api/{path}"))
            .header(header::COOKIE, &session)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    };
    let user = get("session").await?;
    ensure!(
        user["account"].get("session").is_none(),
        "Session secret exposed"
    );
    ensure!(
        user["account"]["can_review"] == true && user["account"]["can_administer"] == true,
        "The demo maintainer cannot review or administer mappings"
    );
    ensure!(
        get("suggestions").await?["total"].as_i64() > Some(0),
        "Unable to load suggestions"
    );
    let review = get("submissions?review=true").await?;
    let submissions = review["submissions"]
        .as_array()
        .context("Unable to list submissions")?;
    ensure!(
        submissions
            .iter()
            .map(|submission| &submission["pull_number"])
            .eq([2, 1].iter()),
        "The demo's pull requests are missing or duplicated"
    );
    let first = &submissions[1];
    ensure!(
        first["login"] == "reader-100" && first["status"] == "open",
        "Unable to inspect the first pull request"
    );
    Ok(())
}
