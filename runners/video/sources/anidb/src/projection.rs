use anyhow::{Context, Result};
use serde_json::{Value, json};
use trakkin_mappings_language::Identifier;
use trakkin_mappings_source::{
    projection::*,
    storage::{ObservationReader, Record},
};

use crate::{
    anime::{self, IMDB, MYANIMELIST, TMDB},
    episode,
};

const NATIVE_LANGUAGES: &[&str] = &["ja", "zh-Hans", "zh-Hant", "zh", "ko", "th"];
const EPISODE_LANGUAGES: &[&str] = &[
    "en", "ja", "x-jat", "zh-Hans", "zh-Hant", "zh", "x-zht", "ko", "x-kot", "th",
];

pub(super) struct NativeProjection;

impl Projection for NativeProjection {
    fn describe<'a>(
        &self,
        obs: &mut Observation<'a>,
        payload: &'a Value,
        kind: &'a str,
        id: &str,
    ) -> Result<()> {
        obs.validate_id(id, payload["id"].as_u64())?;
        obs.source_url = Some(format!("https://anidb.net/{kind}/{id}"));
        obs.text("update", payload["update"].as_str());
        obs.text("type", payload["type"].as_str());
        if kind == "episode" {
            obs.first_date = payload["airdate"].as_str().map(str::to_owned);
            obs.year = year(&payload["airdate"]);
            obs.status = payload["status"].as_str();
            obs.text("episode_type", payload["episode_type"].as_str());
            obs.text("epno", payload["epno"].as_str());
            obs.number("episode_number", &payload["number"]);
            obs.text("title", episode_titles(payload).next());
            let titles = &payload["titles"];
            obs.text("title_english", titles["en"].as_str());
            obs.text("title_native", text_fields(titles, NATIVE_LANGUAGES).next());
            obs.add_titles(TitleKind::English, text_fields(titles, &["en"]));
            obs.add_titles(TitleKind::Native, text_fields(titles, NATIVE_LANGUAGES));
            obs.add_titles(
                TitleKind::Romanized,
                text_fields(titles, &["x-jat", "x-zht", "x-kot"]),
            );
            obs.add_titles(
                TitleKind::Alias,
                titles
                    .as_object()
                    .into_iter()
                    .flat_map(|map| map.values())
                    .filter_map(Value::as_str),
            );
            return Ok(());
        }
        obs.fact("tags", vec!["animation"]);
        obs.year = year(&payload["startdate"]);
        obs.first_date = payload["startdate"].as_str().map(str::to_owned);
        obs.last_date = payload["enddate"].as_str().map(str::to_owned);
        obs.image_url = payload["picture"].as_str().and_then(image_url);
        obs.add_count("episode", verified_episode_count(payload));
        obs.number("episode_count", &payload["episodecount"]);
        add_titles(obs, payload);
        add_relations(obs, &payload["relatedanime"]);
        for (kind, entities) in payload["resources"].as_object().into_iter().flatten() {
            if let Some(reference) = unambiguous_link(kind, entities) {
                obs.add_link(&reference, &format!("resources.{kind}"));
            }
        }
        Ok(())
    }

    fn type_label(&self, _kind: &str) -> &'static str {
        "Anime"
    }

    fn media_class(&self, kind: &str) -> Option<MediaClass> {
        (kind == "anime").then(|| "video".parse().unwrap())
    }

    fn targets(&self, kind: &str) -> &'static [&'static str] {
        if kind == "anime" {
            episode::TARGETS
        } else {
            &[]
        }
    }

    fn target(&self, kind: &str, target: &str) -> Option<TargetDescriptor> {
        if kind != "anime" {
            return None;
        }
        episode::Kind::for_target(target).map(episode::Kind::descriptor)
    }

    fn complete(&self, obs: &Observation<'_>, target: &str) -> bool {
        obs.last_date.is_some() && obs.counts.contains_key(target)
    }

    fn structure(
        &self,
        _reader: &mut ObservationReader<'_>,
        obs: &Observation<'_>,
        record: &Record,
        target: &Identifier,
    ) -> Result<(bool, Vec<Unit>)> {
        let kind =
            episode::Kind::for_target(target.as_str()).context("Unknown AniDB episode target")?;
        let units = kind
            .entries(&record.payload)
            .map(|(number, episode)| episode_unit(target, number, episode))
            .collect::<Result<Vec<_>>>()?;
        Ok((self.complete(obs, target.as_str()), units))
    }

    fn member_details(&self, member: &Record) -> Option<UnitDetails> {
        episode_details(&member.payload).known()
    }

    fn structural_routes(&self, kind: &str, record: &Record) -> Value {
        let payload = &record.payload;
        if kind == "episode" {
            return json!([payload["epno"], payload["type"]]);
        }
        let episodes: Vec<_> = episode::regular(payload)
            .map(|(number, episode)| {
                json!([
                    number,
                    episode["id"],
                    episode["titles"],
                    episode["airdate"],
                    episode["length"]
                ])
            })
            .collect();
        json!([payload["episodecount"], payload["enddate"], episodes])
    }

    fn fixtures(&self) -> Vec<(&'static str, Value, Value)> {
        let document =
            anime::document(include_str!("../tests/fixtures/anime.xml")).expect("AniDB XML");
        let payload = json!(anime::parse(&document, "1").expect("AniDB fixture"));
        let mut episode = payload["episodes"][0].clone();
        episode["anime_id"] = json!(1);
        vec![
            ("anime:1", payload, Value::Null),
            ("episode:11", episode, json!({"parent":"anime:1"})),
        ]
    }
}

fn add_titles<'a>(obs: &mut Observation<'a>, payload: &'a Value) {
    let main = match payload["title_language"].as_str() {
        Some("en") => TitleKind::English,
        Some(lang) if lang.starts_with("x-") => TitleKind::Romanized,
        _ => TitleKind::Native,
    };
    obs.title("title", main, payload["title"].as_str());
    obs.title(
        "title_english",
        TitleKind::English,
        payload["title_english"].as_str(),
    );
    obs.title(
        "title_native",
        TitleKind::Native,
        payload["title_native"].as_str(),
    );
    obs.add_titles(TitleKind::Alias, aliases(payload, &["aliases"]));
}

fn image_url(name: &str) -> Option<String> {
    let (stem, "jpg" | "png" | "jpeg" | "gif") = name.split_once('.')? else {
        return None;
    };
    (!stem.is_empty() && stem.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| format!("https://cdn.anidb.net/images/main/{name}"))
}

fn add_relations<'a>(obs: &mut Observation<'a>, relations: &'a Value) {
    for related in relations.as_array().into_iter().flatten() {
        let kind = match related["type"].as_str() {
            Some("Sequel") => RelationKind::Sequel,
            Some("Prequel") => RelationKind::Prequel,
            Some("Parent Story") => RelationKind::Parent,
            Some("Side Story") => RelationKind::SideStory,
            Some("Alternative Setting") => RelationKind::Alternative,
            _ => RelationKind::Other,
        };
        obs.add_relation(&related["type"], kind, "anime", &related["id"]);
    }
}

fn unambiguous_link(kind: &str, entities: &Value) -> Option<String> {
    let [entity] = entities.as_array()?.as_slice() else {
        return None;
    };
    match (kind, entity.as_array()?.as_slice()) {
        (MYANIMELIST, [id]) => Some(format!("net.myanimelist://anime/{}", numeric_external(id)?)),
        (IMDB, [id]) => source_imdb::title(id.as_str()?),
        (TMDB, [id, domain]) => {
            let domain @ ("movie" | "tv") = domain.as_str()? else {
                return None;
            };
            Some(format!(
                "org.themoviedb://{domain}/{}",
                numeric_external(id)?
            ))
        }
        _ => None,
    }
}

fn episode_titles(payload: &Value) -> impl Iterator<Item = &str> {
    text_fields(&payload["titles"], EPISODE_LANGUAGES)
}

fn verified_episode_count(payload: &Value) -> Option<u64> {
    let count = payload["episodecount"].as_u64()?;
    let numbers = episode::regular(payload).map(|(number, _)| number);
    numbers.eq(1..=count).then_some(count)
}

fn episode_unit(target: &Identifier, number: u64, episode: &Value) -> Result<Unit> {
    let id = episode["id"].as_u64().context("Missing episode ID")?;
    let mut unit = Unit::new(coords(&[(target.as_str(), number.to_string())]));
    unit.native_id = Some(id.to_string());
    unit.reference = Some(crate::DEFINITION.reference("episode", &id.to_string())?);
    unit.details = episode_details(episode);
    Ok(unit)
}

fn episode_details(episode: &Value) -> UnitDetails {
    let duration = episode["length"]
        .as_u64()
        .and_then(|minutes| minutes.checked_mul(60));
    UnitDetails::from_fields(
        &episode["titles"],
        EPISODE_LANGUAGES,
        episode["airdate"].as_str(),
        duration,
    )
}
