use anyhow::{Result, bail};
use serde_json::Value;
use trakkin_mappings_language::Identifier;
use trakkin_mappings_source::{projection::*, storage::Record};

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
        obs.source_url = Some(format!("https://www.themoviedb.org/movie/{id}"));
        obs.status = payload["status"].as_str();
        obs.poster_url = payload["poster_path"].as_str().and_then(poster_url);
        obs.year = year(&payload["release_date"]);
        obs.first_date = payload["release_date"].as_str().map(str::to_owned);
        obs.title("name", payload["title"].as_str());
        obs.title("original_title", payload["original_title"].as_str());
        obs.text("original_language", payload["original_language"].as_str());
        obs.number("runtime_minutes", &payload["runtime"]);
        Ok(())
    }

    fn media_class(&self, kind: &str) -> Option<MediaClass> {
        (kind == "movie").then(|| "video".parse().unwrap())
    }

    fn targets(&self, _kind: &str) -> &'static [&'static str] {
        &[]
    }

    fn target(&self, _kind: &str, _target: &str) -> Option<TargetDescriptor> {
        None
    }

    fn structure(
        &self,
        _obs: &Observation<'_>,
        _record: &Record,
        target: &Identifier,
    ) -> Result<(bool, Vec<Unit>)> {
        bail!("unsupported target {target}")
    }

    fn fixtures(&self) -> Vec<(&'static str, Value, Value)> {
        vec![(
            "movie:1",
            serde_json::json!({"id":1,"title":"Fixture"}),
            Value::Null,
        )]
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
