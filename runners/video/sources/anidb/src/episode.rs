use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::Value;
use trakkin_mappings_source::projection::TargetDescriptor;

#[derive(Serialize)]
pub(super) struct Kind {
    #[serde(rename = "type")]
    pub code: &'static str,
    #[serde(rename = "episode_type")]
    name: &'static str,
    #[serde(skip)]
    pub prefix: &'static str,
    #[serde(skip)]
    target: &'static str,
}

macro_rules! episode_kinds {
    ($($code:literal => ($prefix:literal, $name:literal, $target:literal)),+ $(,)?) => {
        pub(super) const TARGETS: &[&str] = &[$($target),+];
        static KINDS: &[Kind] = &[$(Kind {
            code: $code,
            prefix: $prefix,
            name: $name,
            target: $target,
        }),+];
    };
}

episode_kinds! {
    "1" => ("",  "regular", "episode"),
    "2" => ("S", "special", "special"),
    "3" => ("C", "credit",  "credit"),
    "4" => ("T", "trailer", "trailer"),
    "5" => ("P", "parody",  "parody"),
    "6" => ("O", "other",   "other"),
}

impl Kind {
    pub fn parse(code: &str, epno: &str) -> Result<(&'static Self, u64)> {
        let kind = KINDS
            .iter()
            .find(|kind| kind.code == code)
            .with_context(|| format!("Unknown AniDB episode type {code}"))?;
        let ordinal = epno
            .strip_prefix(kind.prefix)
            .context("Mismatched episode type and number")?;
        let number = ordinal.parse::<u64>()?;
        ensure!(
            number > 0 && number.to_string() == ordinal,
            "Invalid AniDB episode number {epno}"
        );
        Ok((kind, number))
    }

    pub fn for_target(target: &str) -> Option<&'static Self> {
        KINDS.iter().find(|kind| kind.target == target)
    }

    pub fn regular(&self) -> bool {
        self.prefix.is_empty()
    }

    pub fn descriptor(&self) -> TargetDescriptor {
        TargetDescriptor {
            comparable: self.regular(),
        }
    }
}

pub(super) fn regular(payload: &Value) -> impl Iterator<Item = u64> {
    let count = payload["episodecount"].as_u64().unwrap_or_default();
    payload["episodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|episode| episode["number"].as_u64())
        .filter(move |&number| number <= count)
}
