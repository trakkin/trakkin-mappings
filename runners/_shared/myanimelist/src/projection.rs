use anyhow::Result;
use serde_json::Value;
use trakkin_mappings_language::Identifier;
use trakkin_mappings_source::{
    projection::*,
    storage::{ObservationReader, Record},
};

use crate::Media;

impl Projection for Media {
    fn describe<'a>(
        &self,
        obs: &mut Observation<'a>,
        payload: &'a Value,
        kind: &'a str,
        id: &str,
    ) -> Result<()> {
        obs.validate_id(id, payload["mal_id"].as_u64())?;
        obs.source_url = Some(format!("https://myanimelist.net/{kind}/{id}"));
        obs.status = payload["status"].as_str();
        obs.listed = !matches!(
            payload["catalogue_status"].as_str(),
            Some("denied" | "deleted")
        );
        let images = &payload["images"];
        obs.image_url = ["large_image_url", "image_url", "small_image_url"]
            .into_iter()
            .flat_map(|size| [&images["webp"][size], &images["jpg"][size]])
            .filter_map(Value::as_str)
            .find_map(public_https_url);
        let dates = match self {
            Self::Anime => &payload["aired"],
            Self::Manga => &payload["published"],
        };
        obs.year = payload["year"].as_u64().or_else(|| year(&dates["from"]));
        obs.first_date = dates["from"]
            .as_str()
            .and_then(|s| s.get(..10))
            .map(str::to_owned);
        obs.last_date = dates["to"]
            .as_str()
            .and_then(|s| s.get(..10))
            .map(str::to_owned);
        match self {
            Self::Anime => {
                obs.add_count("episode", payload["episodes"].as_u64());
                obs.fact("tags", vec!["animation"]);
            }
            Self::Manga => {
                obs.add_count("chapter", payload["chapters"].as_u64());
                obs.add_count("volume", payload["volumes"].as_u64());
                if let Some(format) = payload["type"].as_str() {
                    let tag = match format {
                        "Light Novel" | "Novel" => "prose",
                        _ => "comic",
                    };
                    obs.fact("tags", vec![tag]);
                }
            }
        }
        obs.title("title", TitleKind::Romanized, payload["title"].as_str());
        obs.title(
            "title_english",
            TitleKind::English,
            payload["title_english"].as_str(),
        );
        obs.title(
            "title_japanese",
            TitleKind::Native,
            payload["title_japanese"].as_str(),
        );
        obs.text("type", payload["type"].as_str());
        obs.text("source_material", payload["source"].as_str());
        obs.add_titles(
            TitleKind::Alias,
            aliases(payload, &["synonyms", "title_synonyms", "titles"]),
        );
        for group in payload["relations"].as_array().into_iter().flatten() {
            for entry in group["entry"].as_array().into_iter().flatten() {
                if let Some(kind) = entry["type"].as_str() {
                    let relation = match group["relation"].as_str() {
                        Some("Sequel") => RelationKind::Sequel,
                        Some("Prequel") => RelationKind::Prequel,
                        Some("Parent Story") => RelationKind::Parent,
                        Some("Side Story") => RelationKind::SideStory,
                        Some("Adaptation") => RelationKind::Adaptation,
                        Some("Alternative Version" | "Alternative Setting") => {
                            RelationKind::Alternative
                        }
                        _ => RelationKind::Other,
                    };
                    obs.add_relation(&group["relation"], relation, kind, &entry["mal_id"]);
                }
            }
        }
        Ok(())
    }

    fn type_label(&self, _kind: &str) -> &'static str {
        match self {
            Self::Anime => "Anime",
            Self::Manga => "Manga",
        }
    }

    fn media_class(&self, kind: &str) -> Option<MediaClass> {
        match (self, kind) {
            (Self::Anime, "anime") => "video".parse().ok(),
            (Self::Manga, "manga") => "print".parse().ok(),
            _ => None,
        }
    }

    fn targets(&self, kind: &str) -> &'static [&'static str] {
        match (self, kind) {
            (Self::Anime, "anime") => &["episode"],
            (Self::Manga, "manga") => &["chapter", "volume"],
            _ => &[],
        }
    }

    fn target(&self, kind: &str, target: &str) -> Option<TargetDescriptor> {
        let dimensions: &'static [(&str, DimensionRole)] = match (self, kind, target) {
            (Self::Manga, "manga", "chapter") => &[("chapter", DimensionRole::Ordinal)],
            (Self::Manga, "manga", "volume") => &[("volume", DimensionRole::Ordinal)],
            (Self::Anime, "anime", "episode") => &[("episode", DimensionRole::Ordinal)],
            _ => return None,
        };
        Some(TargetDescriptor {
            dimensions,
            comparable: true,
            views: &[],
            extras: &[],
        })
    }

    fn complete(&self, obs: &Observation<'_>, _target: &str) -> bool {
        match self {
            Self::Anime => obs.status == Some("Finished Airing"),
            Self::Manga => matches!(obs.status, Some("Finished" | "Finished Publishing")),
        }
    }

    fn structure(
        &self,
        _reader: &mut ObservationReader<'_>,
        obs: &Observation<'_>,
        record: &Record,
        target: &Identifier,
    ) -> Result<(bool, Vec<Unit>)> {
        let episodes = record.payload["episode_records"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let count = obs
            .counts
            .get(target.as_str())
            .copied()
            .or_else(|| {
                (target.as_str() == "episode")
                    .then(|| episodes.iter().filter_map(|e| e["mal_id"].as_u64()).max())
                    .flatten()
            })
            .unwrap_or_default();
        let mut units = sequence(target, count)?;
        if target.as_str() == "episode" {
            for episode in episodes {
                let Some(id) = episode["mal_id"].as_u64() else {
                    continue;
                };
                if let Some(unit) = id.checked_sub(1).and_then(|n| units.get_mut(n as usize)) {
                    unit.native_id = Some(id.to_string());
                    unit.details = UnitDetails::from_fields(
                        episode,
                        &["title", "title_japanese", "title_romanji"],
                        episode["aired"].as_str(),
                        episode["duration"].as_u64(),
                    );
                }
            }
        }
        Ok((self.complete(obs, target.as_str()), units))
    }

    fn structural_routes(&self, _kind: &str, record: &Record) -> Value {
        match self {
            Self::Anime => record.payload["episode_records"].clone(),
            Self::Manga => Value::Null,
        }
    }

    fn fixtures(&self) -> Vec<(&'static str, Value, Value)> {
        match self {
            Self::Anime => vec![(
                "anime:1",
                serde_json::json!({"mal_id":1,"episodes":4,"status":"Finished Airing","episode_records":[{"mal_id":3,"aired":"2027-01-02","title":"Third"}]}),
                Value::Null,
            )],
            Self::Manga => vec![(
                "manga:2",
                serde_json::json!({"mal_id":2,"chapters":5,"volumes":2,"status":"Finished Publishing"}),
                Value::Null,
            )],
        }
    }
}
