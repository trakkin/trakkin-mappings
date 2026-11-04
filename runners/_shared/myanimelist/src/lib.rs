mod details;
mod inventory;
mod projection;

use std::{num::NonZeroU32, time::Duration};

use anyhow::{Context, Result, ensure};
use reqwest::{Url, header::HeaderValue};
use serde_json::{Value, json};
use tokio::runtime::{Builder, Runtime};
use trakkin_mappings_source::{
    FetchRequest, Mode, ObservedRecord, Page, RefreshPolicy, RequestCounter, Resume, Source,
    http::AsyncHttp,
    inventory::InventoryDiscovery,
    registry::{Attribution, Catalogue, SourceDefinition, numeric_key, required_env},
};

const NAMESPACE: &str = "net.myanimelist";
const CATALOGUE: Catalogue = Catalogue::new("anime", &["anime"]);

pub const ANIME: SourceDefinition = SourceDefinition {
    namespace: NAMESPACE,
    icon_url: Some("https://cdn.simpleicons.org/myanimelist/FFFFFF"),
    attribution: Some(Attribution {
        name: "MyAnimeList",
        url: "https://myanimelist.net",
        note: "Data sourced through the Tenrai API.",
    }),
    domains: CATALOGUE.domains,
    catalogues: &[CATALOGUE],
    open: |catalogue| {
        ensure!(catalogue == CATALOGUE, "Invalid MyAnimeList catalogue");
        let key = required_env("TRAKKIN_MAPPINGS_SOURCE_TENRAI_SERVER_KEY")?;
        Ok(Box::new(MyAnimeList::new(&key)?))
    },
    record_key: numeric_key,
    projection: &projection::NativeProjection,
    projection_id: CATALOGUE.root,
    projection_revision: 1,
};

const DETAIL_REFRESH: RefreshPolicy = RefreshPolicy::Rolling {
    interval_seconds: NonZeroU32::new(30 * 86_400).unwrap(),
};

struct MyAnimeList {
    http: AsyncHttp,
    runtime: Runtime,
    endpoint: Url,
    server_key: HeaderValue,
}

impl MyAnimeList {
    fn new(server_key: &str) -> Result<Self> {
        Self::with_endpoint_and_interval(
            server_key,
            "https://api.tenrai.org/v1/",
            Duration::from_millis(250),
        )
    }

    fn with_endpoint_and_interval(
        server_key: &str,
        endpoint: &str,
        interval: Duration,
    ) -> Result<Self> {
        ensure!(!server_key.trim().is_empty(), "Tenrai server key is empty");
        let mut server_key =
            HeaderValue::from_str(server_key).context("Invalid Tenrai server key header")?;
        server_key.set_sensitive(true);
        let endpoint = Url::parse(&format!("{}/", endpoint.trim_end_matches('/')))
            .context("Invalid Tenrai API endpoint")?;
        ensure!(
            matches!(endpoint.scheme(), "http" | "https")
                && endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.query().is_none()
                && endpoint.fragment().is_none(),
            "Invalid Tenrai API endpoint"
        );
        Ok(Self {
            http: AsyncHttp::new(interval)?,
            runtime: Builder::new_current_thread().enable_all().build()?,
            endpoint,
            server_key,
        })
    }
}

impl Source for MyAnimeList {
    fn record_domain<'a>(&self, key: &'a str) -> Option<&'a str> {
        parse_key(key).ok().map(|_| CATALOGUE.root)
    }

    fn replication_catalogue(&self) -> Option<Catalogue> {
        Some(CATALOGUE)
    }

    fn source(&self) -> &str {
        NAMESPACE
    }

    fn request_counter(&self) -> Option<RequestCounter> {
        Some(self.http.requests.clone())
    }

    fn required_catalogue_domains(&self) -> Vec<&str> {
        CATALOGUE.domains.to_vec()
    }

    fn refresh_policy(&self, domain: &str) -> RefreshPolicy {
        if domain == CATALOGUE.root {
            DETAIL_REFRESH
        } else {
            RefreshPolicy::OnChange
        }
    }

    fn resume(&self, _mode: Mode) -> Resume {
        Resume::Cursor
    }

    fn record_metadata(&self, key: &str, payload: &Value) -> Option<Value> {
        self.record_domain(key)?;
        let state = payload["catalogue_status"].as_str().unwrap_or("active");
        Some(json!({
            "provider":"tenrai",
            "api_version":"v1",
            "catalogue_status":state
        }))
    }

    fn discover(&mut self, _: Mode, _: Option<i64>, _: &Value, _: i64) -> Result<Page> {
        anyhow::bail!("Tenrai discovery requires a durable source inventory");
    }

    fn inventory_discovery(&mut self) -> Option<&mut dyn InventoryDiscovery> {
        Some(self)
    }

    fn fetch(&mut self, requests: &[FetchRequest]) -> Result<Vec<Option<ObservedRecord>>> {
        self.fetch_details(requests)
    }
}

fn parse_key(key: &str) -> Result<u64> {
    let (kind, id) = key.split_once(':').context("Invalid MAL key")?;
    ensure!(kind == CATALOGUE.root, "Unselected Tenrai fetch domain");
    let number = id.parse::<u64>().context("Invalid MAL ID")?;
    ensure!(number > 0 && id == number.to_string(), "Invalid MAL key");
    Ok(number)
}

#[cfg(test)]
mod tests;
