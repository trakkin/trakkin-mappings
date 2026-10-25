use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use trakkin_mappings_language::Identifier;
use trakkin_mappings_source::{
    projection::*,
    storage::{ObservationReader, Record},
};

use crate::Tmdb;

pub(super) struct NativeProjection;

impl Projection for NativeProjection {
    fn describe<'a>(
        &self,
        obs: &mut Observation<'a>,
        payload: &'a Value,
        kind: &'a str,
        id: &str,
    ) -> Result<()> {
        if kind == "episode_group" {
            obs.validate_id(id, payload["id"].as_str())?;
        } else {
            obs.validate_id(id, payload["id"].as_u64())?;
        }
        obs.source_url = source_url(kind, obs, payload);
        obs.status = payload["status"].as_str();
        for (id, field) in [
            (&payload["external_ids"]["imdb_id"], "external_ids.imdb_id"),
            (&payload["imdb_id"], "imdb_id"),
        ] {
            if let Some(title) = id.as_str().and_then(source_imdb::title) {
                obs.add_link(&title, field);
            }
        }
        let tvdb_kind = match kind {
            "tv" => Some("series"),
            "season" | "episode" => Some(kind),
            _ => None,
        };
        if let (Some(kind), Some(id)) = (
            tvdb_kind,
            numeric_external(&payload["external_ids"]["tvdb_id"]),
        ) {
            obs.add_link(
                &format!("com.thetvdb://{kind}/{id}"),
                "external_ids.tvdb_id",
            );
        }
        obs.poster_url = payload["poster_path"].as_str().and_then(poster_url);
        obs.year = year(
            &payload[if kind == "movie" {
                "release_date"
            } else {
                "first_air_date"
            }],
        );
        let first = if kind == "movie" {
            "release_date"
        } else {
            "first_air_date"
        };
        obs.first_date = payload[first].as_str().map(str::to_owned);
        obs.last_date = payload["last_air_date"].as_str().map(str::to_owned);
        obs.add_count(
            "episode",
            payload["number_of_episodes"]
                .as_u64()
                .or_else(|| payload["episode_count"].as_u64()),
        );
        obs.add_count("season", payload["number_of_seasons"].as_u64());
        obs.title(
            "name",
            TitleKind::English,
            text_fields(payload, &["name", "title"]).find(|s| !s.trim().is_empty()),
        );
        obs.add_titles(TitleKind::English, text_fields(payload, &["title"]));
        obs.title(
            "original_title",
            TitleKind::Native,
            payload["original_title"].as_str(),
        );
        obs.title(
            "original_name",
            TitleKind::Native,
            payload["original_name"].as_str(),
        );
        obs.text("original_language", payload["original_language"].as_str());
        obs.number("runtime_minutes", &payload["runtime"]);
        if let Some(genres) = payload["genres"].as_array() {
            let animated = genres.iter().any(|genre| genre["id"] == 16);
            obs.fact("tags", if animated { vec!["animation"] } else { vec![] });
        }
        Ok(())
    }

    fn media_class(&self, kind: &str) -> Option<MediaClass> {
        matches!(kind, "tv" | "movie" | "episode_group").then(|| "video".parse().unwrap())
    }

    fn date_meaning(&self, kind: &str) -> DateMeaning {
        if kind == "movie" {
            DateMeaning::Release
        } else {
            DateMeaning::FirstRelease
        }
    }

    fn targets(&self, kind: &str) -> &'static [&'static str] {
        match kind {
            "tv" => &["season", "episode"],
            "season" | "episode_group" => &["episode"],
            _ => &[],
        }
    }

    fn target(&self, kind: &str, target: &str) -> Option<TargetDescriptor> {
        let dimensions: &'static [(&str, DimensionRole)] = match (kind, target) {
            ("tv", "season") => &[("season", DimensionRole::Ordinal)],
            ("tv" | "season", "episode") => &[
                ("season", DimensionRole::Segment),
                ("episode", DimensionRole::Ordinal),
            ],
            ("episode_group", "episode") => &[
                ("group", DimensionRole::Segment),
                ("episode", DimensionRole::Ordinal),
            ],
            _ => return None,
        };
        Some(TargetDescriptor {
            dimensions,
            comparable: target == "episode",
            views: &[],
            extras: &[("season", "0")],
        })
    }

    fn structure(
        &self,
        reader: &mut ObservationReader<'_>,
        obs: &Observation<'_>,
        record: &Record,
        target: &Identifier,
    ) -> Result<(bool, Vec<Unit>)> {
        let p = &record.payload;
        let source = obs.reference.namespace();
        let mut units = Vec::new();
        let mut complete = true;
        let mut add = |kind: &str, id: String, at, entry| -> Result<()> {
            let mut unit = Unit::new(at);
            unit.details = member_details(entry).unwrap_or_default();
            unit.reference = Some(format!("{source}://{kind}/{id}").parse()?);
            units.push(unit);
            Ok(())
        };
        match (obs.kind, target.as_str()) {
            (Some("tv"), "season") => {
                complete = p["seasons"].is_array();
                for row in entries(&p["seasons"]) {
                    if let (Some(id), Some(number)) =
                        (row["id"].as_u64(), row["season_number"].as_i64())
                    {
                        add(
                            "season",
                            id.to_string(),
                            coords(&[("season", number.to_string())]),
                            row,
                        )?;
                    } else {
                        complete = false;
                    }
                }
            }
            (Some("episode_group"), "episode") => {
                complete = p["groups"].is_array();
                for group in entries(&p["groups"]) {
                    let Some(segment) = group["order"].as_number() else {
                        complete = false;
                        continue;
                    };
                    for row in entries(&group["episodes"]) {
                        if let (Some(id), Some(episode)) =
                            (row["id"].as_u64(), row["order"].as_i64())
                        {
                            add(
                                "episode",
                                id.to_string(),
                                coords(&[
                                    ("group", segment.to_string()),
                                    ("episode", episode.to_string()),
                                ]),
                                row,
                            )?;
                        } else {
                            complete = false;
                        }
                    }
                }
            }
            (Some("tv" | "season"), "episode") => {
                let mut hydrated = BTreeMap::new();
                let summaries: &[Value] = if obs.kind == Some("tv") {
                    let summaries = p["seasons"].as_array().context("no saved seasons")?;
                    reader.ensure_structure_ready(Tmdb::NAMESPACE, &record.key, None)?;
                    let keys = entries(&p["seasons"])
                        .filter_map(|s| s["id"].as_u64())
                        .map(|id| format!("season:{id}"))
                        .collect::<Vec<_>>();
                    for batch in keys.chunks(128) {
                        let keys = batch.iter().map(String::as_str).collect::<Vec<_>>();
                        reader.ensure_roots_ready(Tmdb::NAMESPACE, &keys)?;
                        for detail in reader.get_many(Tmdb::NAMESPACE, &keys)? {
                            if !detail.deleted
                                && detail.metadata["parent"].as_str() == Some(record.key.as_str())
                            {
                                hydrated.insert(detail.key, detail.payload);
                            }
                        }
                    }
                    summaries
                } else {
                    std::slice::from_ref(p)
                };
                for summary in summaries {
                    let Some(number) = summary["season_number"].as_i64() else {
                        complete = false;
                        continue;
                    };
                    let detail = if obs.kind == Some("tv") {
                        let Some(detail) = summary["id"]
                            .as_u64()
                            .and_then(|id| hydrated.get(&format!("season:{id}")))
                        else {
                            complete = false;
                            continue;
                        };
                        if detail["season_number"] != summary["season_number"] {
                            complete = false;
                            continue;
                        }
                        detail
                    } else {
                        summary
                    };
                    let Some(episodes) = detail["episodes"].as_array() else {
                        complete = false;
                        continue;
                    };
                    complete &= detail.get("episode_listing_disagreements").is_none()
                        && summary["episode_count"]
                            .as_u64()
                            .is_none_or(|count| count == episodes.len() as u64);
                    for row in episodes {
                        if let (Some(id), Some(episode)) =
                            (row["id"].as_u64(), row["episode_number"].as_i64())
                            && row["season_number"].as_i64() == Some(number)
                        {
                            add(
                                "episode",
                                id.to_string(),
                                coords(&[
                                    ("season", number.to_string()),
                                    ("episode", episode.to_string()),
                                ]),
                                row,
                            )?;
                        } else {
                            complete = false;
                        }
                    }
                }
            }
            _ => bail!("unsupported target {target}"),
        }
        Ok((complete, units))
    }

    fn structural_routes(&self, kind: &str, record: &Record) -> Value {
        let payload = &record.payload;
        match kind {
            "tv" => {
                let mut routes: Vec<_> = entries(&payload["seasons"])
                    .map(|season| {
                        serde_json::json!([
                            season["id"],
                            season["season_number"],
                            season["episode_count"]
                        ])
                    })
                    .collect();
                routes.sort_unstable_by_key(Value::to_string);
                Value::Array(routes)
            }
            "season" => serde_json::json!([
                payload["season_number"],
                entries(&payload["episodes"])
                    .map(|row| serde_json::json!([
                        row["id"],
                        row["season_number"],
                        row["episode_number"],
                        row["air_date"],
                        row["runtime"]
                    ]))
                    .collect::<Vec<_>>(),
                payload["episode_listing_disagreements"]
            ]),
            "episode_group" => payload["groups"].clone(),
            "episode" => serde_json::json!([
                payload["show_id"],
                record.metadata["season_id"],
                payload["season_number"],
                payload["episode_number"]
            ]),
            _ => Value::Null,
        }
    }

    fn member_details(&self, member: &Record) -> Option<UnitDetails> {
        member_details(&member.payload)
    }

    fn fixtures(&self) -> Vec<(&'static str, Value, Value)> {
        vec![
            (
                "tv:1",
                serde_json::json!({"id":1,"seasons":[{"id":1,"season_number":0,"episode_count":1}]}),
                Value::Null,
            ),
            (
                "season:1",
                serde_json::json!({"id":1,"season_number":0,"episodes":[{"id":4,"season_number":0,"episode_number":0}]}),
                serde_json::json!({"parent":"tv:1"}),
            ),
            (
                "episode_group:test",
                serde_json::json!({"id":"test","groups":[{"order":0,"episodes":[{"id":4,"order":0}]}]}),
                serde_json::json!({"parent":"tv:1"}),
            ),
            (
                "movie:1",
                serde_json::json!({"id":1,"title":"Fixture"}),
                Value::Null,
            ),
        ]
    }
}

fn entries(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn source_url(kind: &str, obs: &Observation<'_>, payload: &Value) -> Option<String> {
    const SITE: &str = "https://www.themoviedb.org";
    let id = obs.native_id;
    if matches!(kind, "movie" | "tv") {
        return Some(format!("{SITE}/{kind}/{id}"));
    }

    let show = match &obs.metadata["parent"] {
        Value::Null => payload["show_id"].as_u64().filter(|&id| id > 0)?,
        _ => obs
            .parent
            .as_ref()?
            .opaque()
            .strip_prefix("tv/")?
            .parse::<u64>()
            .ok()?,
    };
    if !payload["show_id"].is_null() && payload["show_id"].as_u64() != Some(show) {
        return None;
    }
    let season = payload["season_number"].as_u64();
    match kind {
        "episode_group" => Some(format!("{SITE}/tv/{show}/episode_group/{id}")),
        "season" => Some(format!("{SITE}/tv/{show}/season/{}", season?)),
        "episode" => Some(format!(
            "{SITE}/tv/{show}/season/{}/episode/{}",
            season?,
            payload["episode_number"].as_u64()?
        )),
        _ => None,
    }
}

fn poster_url(path: &str) -> Option<String> {
    let file = path.strip_prefix('/')?;
    if file.is_empty()
        || matches!(file, "." | "..")
        || !file
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    {
        return None;
    }
    public_https_url(&format!("https://image.tmdb.org/t/p/w500/{file}"))
}

fn member_details(payload: &Value) -> Option<UnitDetails> {
    UnitDetails::from_fields(
        payload,
        &["name"],
        payload["air_date"].as_str(),
        payload["runtime"]
            .as_u64()
            .and_then(|minutes| minutes.checked_mul(60)),
    )
    .known()
}
