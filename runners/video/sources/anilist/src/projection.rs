use anyhow::Result;
use serde_json::Value;
use trakkin_mappings_source::projection::*;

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
        }
        let title = &payload["title"];
        obs.title("title_romaji", title["romaji"].as_str());
        obs.title("title_english", title["english"].as_str());
        obs.title("title_native", title["native"].as_str());
        obs.add_titles(aliases(payload, &["synonyms"]));
        for edge in payload["relations"]["edges"]
            .as_array()
            .into_iter()
            .flatten()
        {
            obs.add_relation(&edge["relationType"], "media", &edge["node"]["id"]);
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

    fn fixtures(&self) -> Vec<(&'static str, Value, Value)> {
        vec![(
            "media:1",
            serde_json::json!({"id":1,"type":"ANIME","status":"RELEASING","episodes":12,"nextAiringEpisode":{"episode":5},"relations":{"edges":[{"relationType":"SEQUEL","node":{"id":2}}]}}),
            Value::Null,
        )]
    }
}
