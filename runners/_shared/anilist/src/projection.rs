use std::num::NonZeroU64;

use anyhow::Result;
use serde_json::Value;
use trakkin_mappings_language::Identifier;
use trakkin_mappings_source::{
    projection::*,
    storage::{ObservationReader, Record},
};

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
        obs.kind = payload["type"].as_str();
        obs.text("media_type", obs.kind);
        obs.text("format", payload["format"].as_str());
        obs.text("source_material", payload["source"].as_str());
        obs.text("country_of_origin", payload["countryOfOrigin"].as_str());
        obs.status = payload["status"].as_str();
        obs.poster_url = text_fields(&payload["coverImage"], &["extraLarge", "large", "medium"])
            .find_map(public_https_url);
        let date = |name: &str| {
            let d = &payload[name];
            chrono::NaiveDate::from_ymd_opt(
                d["year"].as_i64()?.try_into().ok()?,
                d["month"].as_u64()?.try_into().ok()?,
                d["day"].as_u64()?.try_into().ok()?,
            )
            .map(|date| date.to_string())
        };
        obs.year = payload["startDate"]["year"].as_u64();
        obs.first_date = date("startDate");
        obs.last_date = date("endDate");
        if obs.kind == Some("ANIME") {
            obs.number("episode_duration_minutes", &payload["duration"]);
            obs.source_url = Some(format!("https://anilist.co/anime/{id}"));
            obs.add_count("episode", payload["episodes"].as_u64());
            if obs.status == Some("RELEASING") {
                let prefix = obs.metadata["airing_prefix"]
                    .as_u64()
                    .and_then(NonZeroU64::new);
                obs.released = match (prefix, obs.metadata["airing_evidence"].as_str()) {
                    (Some(units), Some("historical")) => Some(Released::Historical {
                        units,
                        revision: obs.metadata["airing_evidence_revision"].as_i64(),
                    }),
                    (Some(units), _) => Some(Released::Observed {
                        units,
                        revision: obs.revision,
                    }),
                    (None, Some("unavailable")) => Some(Released::Unavailable),
                    (None, _) => None,
                };
            }
            obs.fact("tags", vec!["animation"]);
            if let Some(id) = payload["idMal"].as_u64().filter(|&id| id > 0) {
                obs.add_link(&format!("net.myanimelist://anime/{id}"), "idMal");
            }
        }
        for link in payload["externalLinks"].as_array().into_iter().flatten() {
            let Some(url) = link["url"]
                .as_str()
                .and_then(|url| url::Url::parse(url).ok())
            else {
                continue;
            };
            if matches!(url.scheme(), "http" | "https")
                && matches!(url.host_str(), Some("imdb.com" | "www.imdb.com"))
                && url.username().is_empty()
                && url.password().is_none()
                && let Some(id) = url
                    .path()
                    .strip_prefix("/title/")
                    .and_then(|path| path.split('/').next())
                    .and_then(source_imdb::title)
            {
                obs.add_link(&id, "externalLinks");
            }
        }
        let title = &payload["title"];
        obs.title(
            "title_romaji",
            TitleKind::Romanized,
            title["romaji"].as_str(),
        );
        obs.title(
            "title_english",
            TitleKind::English,
            title["english"].as_str(),
        );
        obs.title("title_native", TitleKind::Native, title["native"].as_str());
        obs.add_titles(TitleKind::Alias, aliases(payload, &["synonyms"]));
        for edge in payload["relations"]["edges"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let relation = match edge["relationType"].as_str() {
                Some("SEQUEL") => RelationKind::Sequel,
                Some("PREQUEL") => RelationKind::Prequel,
                Some("PARENT") => RelationKind::Parent,
                Some("SIDE_STORY") => RelationKind::SideStory,
                Some("ADAPTATION" | "SOURCE") => RelationKind::Adaptation,
                Some("ALTERNATIVE") => RelationKind::Alternative,
                _ => RelationKind::Other,
            };
            obs.add_relation(
                &edge["relationType"],
                relation,
                "media",
                &edge["node"]["id"],
            );
        }
        Ok(())
    }

    fn media_class(&self, kind: &str) -> Option<MediaClass> {
        (kind == "ANIME").then(|| "video".parse().unwrap())
    }

    fn targets(&self, kind: &str) -> &'static [&'static str] {
        match kind {
            "ANIME" => &["episode"],
            _ => &[],
        }
    }

    fn target(&self, kind: &str, target: &str) -> Option<TargetDescriptor> {
        matches!((kind, target), ("ANIME" | "media", "episode")).then_some(TargetDescriptor {
            dimensions: &[("episode", DimensionRole::Ordinal)],
            comparable: true,
            views: &[],
            extras: &[],
        })
    }

    fn observed_count(&self, obs: &Observation<'_>, record: &Record, target: &str) -> Option<u64> {
        if obs.status == Some("RELEASING") {
            let count = match obs.released.and_then(Released::units) {
                Some(units) => units,
                None => record.payload["nextAiringEpisode"]["episode"]
                    .as_u64()?
                    .checked_sub(1)?,
            };
            Some(
                obs.counts
                    .get(target)
                    .map_or(count, |&total| count.min(total)),
            )
            .filter(|&n| n > 0)
        } else {
            obs.counts.get(target).copied()
        }
    }

    fn complete(&self, obs: &Observation<'_>, _target: &str) -> bool {
        matches!(obs.status, Some("FINISHED" | "CANCELLED"))
    }

    fn structure(
        &self,
        _reader: &mut ObservationReader<'_>,
        obs: &Observation<'_>,
        record: &Record,
        target: &Identifier,
    ) -> Result<(bool, Vec<Unit>)> {
        let complete = self.complete(obs, target.as_str());
        let payload = &record.payload;
        let count = self
            .observed_count(obs, record, target.as_str())
            .unwrap_or_default();
        let mut units = sequence(target, count)?;
        let duration = payload["duration"].as_u64().and_then(|n| n.checked_mul(60));
        for unit in &mut units {
            unit.details.duration_seconds = duration;
        }
        for episode in payload["airingSchedule"]["nodes"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let Some(unit) = episode["episode"]
                .as_u64()
                .and_then(|n| n.checked_sub(1))
                .and_then(|n| units.get_mut(n as usize))
            {
                unit.details.date = episode["airingAt"]
                    .as_i64()
                    .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                    .map(|date| date.date_naive().to_string());
            }
        }
        Ok((complete, units))
    }

    fn fixtures(&self) -> Vec<(&'static str, Value, Value)> {
        vec![(
            "media:1",
            serde_json::json!({"id":1,"type":"ANIME","status":"RELEASING","episodes":12,"nextAiringEpisode":{"episode":5},"airingSchedule":{"nodes":[{"id":4,"episode":4,"airingAt":12345678}]},"relations":{"edges":[{"relationType":"SEQUEL","node":{"id":2}}]}}),
            Value::Null,
        )]
    }
}
