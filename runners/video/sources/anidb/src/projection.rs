use anyhow::Result;
use serde_json::{Value, json};
use trakkin_mappings_source::projection::*;

use crate::{anime, episode};

pub(super) struct NativeProjection;

impl Projection for NativeProjection {
    fn describe<'a>(
        &self,
        obs: &mut Observation<'a>,
        payload: &'a Value,
        _kind: &'a str,
        id: &str,
    ) -> Result<()> {
        obs.validate_id(id, payload["id"].as_u64())?;
        obs.source_url = Some(format!("https://anidb.net/anime/{id}"));
        obs.text("type", payload["type"].as_str());
        obs.year = year(&payload["startdate"]);
        obs.first_date = payload["startdate"].as_str().map(str::to_owned);
        obs.last_date = payload["enddate"].as_str().map(str::to_owned);
        obs.poster_url = payload["picture"].as_str().and_then(poster_url);
        obs.add_count("episode", verified_episode_count(payload));
        obs.number("episode_count", &payload["episodecount"]);
        add_titles(obs, payload);
        add_relations(obs, &payload["relatedanime"]);
        Ok(())
    }

    fn media_class(&self, _kind: &str) -> Option<MediaClass> {
        Some("video".parse().unwrap())
    }

    fn targets(&self, _kind: &str) -> &'static [&'static str] {
        episode::TARGETS
    }

    fn fixtures(&self) -> Vec<(&'static str, Value)> {
        let document =
            anime::document(include_str!("../tests/fixtures/anime.xml")).expect("AniDB XML");
        vec![(
            "anime:1",
            json!(anime::parse(&document, "1").expect("AniDB fixture")),
        )]
    }
}

fn add_titles<'a>(obs: &mut Observation<'a>, payload: &'a Value) {
    obs.title("title", payload["title"].as_str());
    obs.title("title_english", payload["title_english"].as_str());
    obs.title("title_native", payload["title_native"].as_str());
    obs.add_titles(aliases(payload, &["aliases"]));
}

fn poster_url(name: &str) -> Option<String> {
    let (stem, "jpg" | "png" | "jpeg" | "gif") = name.split_once('.')? else {
        return None;
    };
    (!stem.is_empty() && stem.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| format!("https://cdn.anidb.net/images/main/{name}"))
}

fn add_relations<'a>(obs: &mut Observation<'a>, relations: &'a Value) {
    for related in relations.as_array().into_iter().flatten() {
        obs.add_relation(&related["type"], "anime", &related["id"]);
    }
}

fn verified_episode_count(payload: &Value) -> Option<u64> {
    let count = payload["episodecount"].as_u64()?;
    episode::regular(payload).eq(1..=count).then_some(count)
}
