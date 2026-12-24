use anyhow::{Context, Result, bail};
use serde_json::Value;
use trakkin_mappings_language::Identifier;
use trakkin_mappings_source::{
    projection::*,
    storage::{ObservationReader, Record},
};

pub(super) struct NativeProjection;

fn member_details(payload: &Value) -> Option<UnitDetails> {
    UnitDetails::from_fields(
        payload,
        &["name"],
        payload["aired"]
            .as_str()
            .or_else(|| payload["firstAired"].as_str()),
        payload["runtime"]
            .as_u64()
            .and_then(|minutes| minutes.checked_mul(60)),
    )
    .known()
}

fn status(payload: &Value) -> Option<&str> {
    payload["status"]
        .as_str()
        .or_else(|| payload["status"]["name"].as_str())
}

impl Projection for NativeProjection {
    fn describe<'a>(
        &self,
        obs: &mut Observation<'a>,
        payload: &'a Value,
        kind: &'a str,
        id: &str,
    ) -> Result<()> {
        let payload = if kind == "series" {
            payload
                .get("series")
                .context("saved TVDB series has no native metadata")?
        } else {
            payload
        };
        obs.validate_id(id, payload["id"].as_u64())?;
        obs.source_url = Some(format!("https://thetvdb.com/dereferrer/{kind}/{id}"));
        for remote in payload["remoteIds"].as_array().into_iter().flatten() {
            match remote["sourceName"]
                .as_str()
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("imdb") => {
                    if let Some(title) = remote["id"].as_str().and_then(source_imdb::title) {
                        obs.add_link(&title, "remoteIds");
                    }
                }
                Some("themoviedb" | "themoviedb.org" | "tmdb" | "the movie database") => {
                    let kind = if kind == "series" { "tv" } else { kind };
                    if let Some(id) = numeric_external(&remote["id"]) {
                        obs.add_link(&format!("org.themoviedb://{kind}/{id}"), "remoteIds");
                    }
                }
                _ => {}
            }
        }
        obs.status = status(payload);
        obs.image_url = payload["image"].as_str().and_then(public_https_url);
        let first = [&payload["firstAired"], &payload["first_release"]["date"]]
            .into_iter()
            .find_map(|value| value.as_str().and_then(release_date));
        obs.year = first
            .and_then(|date| date.get(..4)?.parse().ok())
            .or_else(|| year(&payload["year"]));
        obs.first_date = first.map(str::to_owned);
        obs.last_date = payload["lastAired"].as_str().map(str::to_owned);
        obs.add_count("episode", payload["episodes"].as_u64());
        obs.title("series_name", TitleKind::Native, payload["name"].as_str());
        obs.text("original_language", payload["originalLanguage"].as_str());
        obs.text("original_country", payload["originalCountry"].as_str());
        obs.number("runtime_minutes", &payload["runtime"]);
        obs.number("average_runtime_minutes", &payload["averageRuntime"]);
        obs.add_titles(TitleKind::Alias, aliases(payload, &["aliases"]));
        if let Some(genres) = payload["genres"].as_array() {
            let animated = genres
                .iter()
                .any(|genre| matches!(genre["name"].as_str(), Some("Animation" | "Anime")));
            obs.fact("tags", if animated { vec!["animation"] } else { vec![] });
        }
        Ok(())
    }

    fn type_label(&self, kind: &str) -> &'static str {
        if kind == "movie" { "Film" } else { "Show" }
    }

    fn coordinate_name(&self, dimension: &str, value: &str) -> Option<&'static str> {
        Some(match (dimension, value) {
            ("season", "0") => "Specials",
            ("order", "official") => "Official order",
            ("order", "dvd") => "DVD order",
            ("order", "absolute") => "Absolute order",
            ("order", "alternate") => "Alternative order",
            ("order", "regional") => "Regional order",
            ("order", "altdvd") => "Alternative DVD order",
            ("order", "alttwo") => "Second alternative order",
            _ => return None,
        })
    }

    fn media_class(&self, kind: &str) -> Option<MediaClass> {
        matches!(kind, "series" | "movie").then(|| "video".parse().unwrap())
    }

    fn date_meaning(&self, kind: &str) -> DateMeaning {
        if kind == "movie" {
            DateMeaning::Release
        } else {
            DateMeaning::FirstRelease
        }
    }

    fn targets(&self, kind: &str) -> &'static [&'static str] {
        if kind == "series" {
            &["episode", "season"]
        } else {
            &[]
        }
    }

    fn target(&self, kind: &str, target: &str) -> Option<TargetDescriptor> {
        let dimensions: &'static [(&str, DimensionRole)] = match (kind, target) {
            ("series", "season") => &[
                ("order", DimensionRole::View),
                ("season", DimensionRole::Ordinal),
            ],
            ("series", "episode") => &[
                ("order", DimensionRole::View),
                ("season", DimensionRole::Segment),
                ("episode", DimensionRole::Ordinal),
            ],
            _ => return None,
        };
        Some(TargetDescriptor {
            dimensions,
            comparable: target == "episode",
            views: &[
                "official",
                "dvd",
                "absolute",
                "alternate",
                "regional",
                "altdvd",
                "alttwo",
            ],
            extras: &[("season", "0")],
        })
    }

    fn structure(
        &self,
        _reader: &mut ObservationReader<'_>,
        obs: &Observation<'_>,
        record: &Record,
        target: &Identifier,
    ) -> Result<(bool, Vec<Unit>)> {
        let payload = &record.payload;
        let orders = payload["series"]["seasonTypes"]
            .as_array()
            .context("no saved view information")?;
        let mut complete = !orders.is_empty();
        let mut units = Vec::new();
        for order in orders {
            let Some(name) = order["type"].as_str() else {
                complete = false;
                continue;
            };
            complete &= payload["episode_order_complete"][name] == true;
            let (rows, number) = match target.as_str() {
                "season" => (&payload["series"]["seasons"], "number"),
                "episode" => (&payload["episode_orders"][name], "number"),
                _ => bail!("unsupported target {target}"),
            };
            for row in rows.as_array().into_iter().flatten() {
                if target.as_str() == "season" && row["type"]["id"] != order["id"] {
                    continue;
                }
                let (Some(id), Some(position)) = (row["id"].as_u64(), row[number].as_i64()) else {
                    complete = false;
                    continue;
                };
                let mut unit = Unit::new(coords(&[
                    ("order", name.into()),
                    (target.as_str(), position.to_string()),
                ]));
                if target.as_str() == "episode" {
                    let Some(season) = row["seasonNumber"].as_i64() else {
                        complete = false;
                        continue;
                    };
                    unit.at.insert("season".parse()?, season.to_string());
                }
                unit.reference =
                    Some(format!("{}://{target}/{id}", obs.reference.namespace()).parse()?);
                let listing = &payload["episode_order_details"][name][id.to_string()];
                unit.details = member_details(listing)
                    .or_else(|| member_details(row))
                    .unwrap_or_default();
                units.push(unit);
            }
        }
        Ok((complete, units))
    }

    fn structural_routes(&self, kind: &str, record: &Record) -> Value {
        let payload = &record.payload;
        match kind {
            "series" => serde_json::json!([
                payload["series"]["seasons"],
                payload["series"]["seasonTypes"],
                payload["episode_orders"],
                payload["episode_order_complete"],
                payload["episode_order_details"]
            ]),
            "season" => serde_json::json!([
                payload["seriesId"],
                payload["number"],
                payload["type"]["id"]
            ]),
            "episode" => {
                let mut seasons: Vec<_> = payload["seasons"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|season| {
                        serde_json::json!([season["id"], season["number"], season["type"]["id"]])
                    })
                    .collect();
                seasons.sort_unstable_by_key(Value::to_string);
                serde_json::json!([
                    payload["seriesId"],
                    payload["seasonNumber"],
                    payload["number"],
                    seasons
                ])
            }
            _ => Value::Null,
        }
    }

    fn member_details(&self, member: &Record) -> Option<UnitDetails> {
        member_details(&member.payload)
    }

    fn fixtures(&self) -> Vec<(&'static str, Value, Value)> {
        vec![
            (
                "series:1",
                serde_json::json!({"series":{"id":1,"seasonTypes":[{"id":1,"type":"aired"},{"id":2,"type":"dvd"}],"seasons":[{"id":1,"type":{"id":1},"number":0},{"id":2,"type":{"id":2},"number":0}]},"episode_order_complete":{"aired":true,"dvd":true},"episode_orders":{"aired":[{"id":5,"seasonNumber":0,"number":0}],"dvd":[{"id":5,"seasonNumber":0,"number":-1}]}}),
                Value::Null,
            ),
            (
                "movie:2",
                serde_json::json!({"id":2,"name":"Fixture"}),
                Value::Null,
            ),
        ]
    }
}
