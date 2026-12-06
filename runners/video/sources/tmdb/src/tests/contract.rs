use std::time::Duration;

use anyhow::{Context, Result};
use reqwest::{Client, redirect::Policy};
use serde_json::{Value, json};
use trakkin_mappings_source::{AcquisitionRequest, Source, TaskDescriptor, TaskRequest};

use crate::Tmdb;

const APPEND_LIMIT: usize = 20;

struct LiveTmdb {
    client: Client,
    token: String,
}

impl LiveTmdb {
    fn new() -> Result<Self> {
        Ok(Self {
            client: Client::builder()
                .redirect(Policy::none())
                .timeout(Duration::from_secs(20))
                .build()?,
            token: std::env::var("TRAKKIN_MAPPINGS_SOURCE_TMDB_TOKEN")
                .context("Set TRAKKIN_MAPPINGS_SOURCE_TMDB_TOKEN to run the live contract")?,
        })
    }

    async fn get(&self, path: &str, append: &[&str]) -> Result<Value> {
        assert!(append.len() <= APPEND_LIMIT);
        let mut request = self
            .client
            .get(format!("https://api.themoviedb.org/3/{path}"))
            .bearer_auth(&self.token);
        if !append.is_empty() {
            request = request.query(&[("append_to_response", append.join(","))]);
        }
        Ok(request.send().await?.error_for_status()?.json().await?)
    }
}

fn numbered<'a>(rows: &'a Value, field: &str, number: u64) -> &'a Value {
    rows.as_array()
        .expect("expected a TMDB listing")
        .iter()
        .find(|row| row[field] == number)
        .unwrap_or_else(|| panic!("TMDB listing has no {field}={number}"))
}

fn membership(season: &Value) -> Vec<(u64, u64, u64, u64)> {
    let mut members: Vec<_> = season["episodes"]
        .as_array()
        .expect("expected a season episode listing")
        .iter()
        .map(|episode| {
            (
                episode["episode_number"].as_u64().expect("episode number"),
                episode["id"].as_u64().expect("native episode ID"),
                episode["season_number"].as_u64().expect("season number"),
                episode["show_id"].as_u64().expect("parent show ID"),
            )
        })
        .collect();
    members.sort_unstable();
    members
}

#[tokio::test]
#[ignore = "Requires the live TMDB API and TRAKKIN_MAPPINGS_SOURCE_TMDB_TOKEN"]
async fn season_endpoint_silently_omits_nested_episode_appends() -> Result<()> {
    let tmdb = LiveTmdb::new()?;
    let response = tmdb
        .get(
            "tv/1399/season/1",
            &["external_ids", "episode/1", "episode/1/external_ids"],
        )
        .await?;
    assert!(response["external_ids"].is_object());
    assert!(!membership(&response).is_empty());
    assert!(response.get("episode/1").is_none());
    assert!(response.get("episode/1/external_ids").is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "Requires the live TMDB API and TRAKKIN_MAPPINGS_SOURCE_TMDB_TOKEN"]
async fn show_endpoint_appends_episode_external_ids_but_omits_nested_native_ids() -> Result<()> {
    let tmdb = LiveTmdb::new()?;
    for show in [1399, 1396] {
        let root = format!("tv/{show}");
        let response = tmdb
            .get(
                &root,
                &[
                    "external_ids",
                    "alternative_titles",
                    "translations",
                    "episode_groups",
                    "season/1",
                    "season/1/external_ids",
                    "season/1/episode/1",
                    "season/1/episode/1/external_ids",
                    "season/1/episode/2/external_ids",
                    "season/1/episode/999999/external_ids",
                ],
            )
            .await?;
        assert_eq!(response["id"], show);
        for route in [
            "external_ids",
            "alternative_titles",
            "translations",
            "episode_groups",
        ] {
            assert!(response[route].is_object(), "missing show append {route}");
        }
        assert!(
            response
                .get("season/1/episode/999999/external_ids")
                .is_none()
        );

        let season = tmdb
            .get(&format!("{root}/season/1"), &["external_ids"])
            .await?;
        let appended = &response["season/1"];
        let summary = numbered(&response["seasons"], "season_number", 1);
        assert!(season["id"].is_u64());
        assert_eq!(summary["id"], season["id"]);
        assert!(appended.get("id").is_none());
        assert_eq!(appended["season_number"], season["season_number"]);
        assert_eq!(membership(appended), membership(&season));
        assert_eq!(response["season/1/external_ids"], season["external_ids"]);
        assert!(response["season/1/episode/1"].is_object());
        assert!(response["season/1/episode/1"].get("id").is_none());

        for number in [1, 2] {
            let route = format!("season/1/episode/{number}");
            let detail = tmdb
                .get(&format!("{root}/{route}"), &["external_ids"])
                .await?;
            let listed = numbered(&appended["episodes"], "episode_number", number);
            for field in [
                "id",
                "season_number",
                "episode_number",
                "name",
                "air_date",
                "runtime",
                "episode_type",
                "overview",
                "production_code",
                "still_path",
            ] {
                assert_eq!(listed[field], detail[field], "{root}/{route} field {field}");
            }
            assert_eq!(listed["show_id"], show);

            let route = format!("{route}/external_ids");
            let mut standalone = tmdb.get(&format!("{root}/{route}"), &[]).await?;
            assert_eq!(
                standalone.as_object_mut().unwrap().remove("id"),
                Some(detail["id"].clone())
            );
            assert_eq!(response[&route], standalone);
            assert_eq!(response[&route], detail["external_ids"]);
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "Requires the live TMDB API and TRAKKIN_MAPPINGS_SOURCE_TMDB_TOKEN"]
async fn season_history_uses_native_season_and_numbered_episode_routes() -> Result<()> {
    let tmdb = LiveTmdb::new()?;
    let season = tmdb.get("tv/44984/season/6", &[]).await?;
    let season_id = season["id"].as_u64().context("Missing TMDB season ID")?;
    let end = chrono::Utc::now().date_naive();
    let start = end - chrono::Days::new(2);
    let history = tmdb
        .get(
            &format!("tv/season/{season_id}/changes?start_date={start}&end_date={end}"),
            &[],
        )
        .await?;
    let changes = history["changes"]
        .as_array()
        .context("Missing TMDB season history")?;
    for change in changes.iter().filter(|change| change["key"] == "episode") {
        for item in change["items"]
            .as_array()
            .context("Missing TMDB history items")?
        {
            if matches!(item["action"].as_str(), Some("updated" | "created")) {
                assert!(item["value"]["episode_id"].as_u64().is_some());
                assert!(item["value"]["episode_number"].as_u64().is_some());
            }
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "Requires the live TMDB API and TRAKKIN_MAPPINGS_SOURCE_TMDB_TOKEN"]
async fn show_episode_group_append_matches_the_independent_listing() -> Result<()> {
    let tmdb = LiveTmdb::new()?;
    let show = 1396;
    let root = tmdb.get(&format!("tv/{show}"), &["episode_groups"]).await?;
    let listing = tmdb.get(&format!("tv/{show}/episode_groups"), &[]).await?;
    assert_eq!(listing["id"], show);
    assert_eq!(root["episode_groups"]["results"], listing["results"]);
    let summary = &listing["results"][0];
    let id = summary["id"]
        .as_str()
        .context("Missing TMDB episode group ID")?;
    let detail = tmdb.get(&format!("tv/episode_group/{id}"), &[]).await?;
    assert_eq!(detail["id"], id);
    let sections = detail["groups"]
        .as_array()
        .context("Missing TMDB group sections")?;
    assert!(!sections.is_empty());
    assert!(sections.iter().all(|section| section["id"] != id));
    Ok(())
}

#[test]
#[ignore = "Requires the live TMDB API and TRAKKIN_MAPPINGS_SOURCE_TMDB_TOKEN"]
fn production_batch_matches_individual_episode_details() -> Result<()> {
    let endpoint = "https://api.themoviedb.org/3";
    let token = LiveTmdb::new()?.token;
    let mut provider =
        Tmdb::with_fixture_endpoints(token, &["season", "episode"], endpoint, endpoint)?;
    let acquire = |provider: &mut Tmdb, task| {
        provider
            .acquire(&[AcquisitionRequest::new("tv:1399", task)])?
            .remove(0)
    };
    let root = acquire(
        &mut provider,
        TaskRequest {
            key: "tv:1399".into(),
            descriptor: TaskDescriptor::default(),
        },
    )?;
    let season = root
        .tasks
        .into_iter()
        .find(|task| {
            task.descriptor
                .stage
                .as_ref()
                .is_some_and(|stage| stage["number"] == 1)
        })
        .context("Missing first season")?;
    let season = acquire(&mut provider, season)?;
    let task = season
        .tasks
        .into_iter()
        .find(|task| task.key.starts_with("@episode-batch:"))
        .context("Missing production episode batch")?;
    let batch = acquire(&mut provider, task)?;
    assert_eq!(batch.records.len(), 9);
    assert!(batch.tasks.is_empty());
    let snapshot = &batch.records[0];
    let individual = provider.fetch(&[trakkin_mappings_source::FetchRequest {
        key: snapshot.key.clone(),
        descriptor: json!(snapshot.descriptor.metadata),
    }])?;
    let stable = |payload: &Option<Value>| {
        let mut value = payload.clone().unwrap();
        let fields = value.as_object_mut().unwrap();
        fields.remove("vote_average");
        fields.remove("vote_count");
        value
    };
    assert_eq!(
        stable(
            &individual
                .into_iter()
                .next()
                .flatten()
                .map(|record| record.payload)
        ),
        stable(&snapshot.value)
    );
    Ok(())
}

#[tokio::test]
#[ignore = "Requires the live TMDB API and TRAKKIN_MAPPINGS_SOURCE_TMDB_TOKEN"]
async fn show_endpoint_returns_twenty_appended_parts_including_season_membership() -> Result<()> {
    let tmdb = LiveTmdb::new()?;
    let routes: Vec<_> = std::iter::once("season/2".to_owned())
        .chain((1..APPEND_LIMIT).map(|number| format!("season/2/episode/{number}/external_ids")))
        .collect();
    let append: Vec<_> = routes.iter().map(String::as_str).collect();
    let response = tmdb.get("tv/456", &append).await?;
    for route in &routes {
        assert!(response[route].is_object(), "missing show append {route}");
    }
    let members = membership(&response["season/2"]);
    assert!(members.len() >= APPEND_LIMIT);
    assert!(
        members
            .iter()
            .all(|(_, id, season, show)| *id > 0 && *season == 2 && *show == 456)
    );
    Ok(())
}
