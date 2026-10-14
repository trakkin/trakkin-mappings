use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::Value;
use trakkin_mappings_source::projection::{DimensionRole, TargetDescriptor};

#[derive(Serialize)]
pub(super) struct Kind {
    #[serde(rename = "type")]
    pub code: &'static str,
    #[serde(rename = "episode_type")]
    name: &'static str,
    #[serde(skip)]
    pub prefix: &'static str,
    #[serde(skip)]
    dimension: [(&'static str, DimensionRole); 1],
}

macro_rules! episode_kinds {
    ($($code:literal => ($prefix:literal, $name:literal, $target:literal)),+ $(,)?) => {
        pub(super) const TARGETS: &[&str] = &[$($target),+];
        static KINDS: &[Kind] = &[$(Kind {
            code: $code,
            prefix: $prefix,
            name: $name,
            dimension: [($target, DimensionRole::Ordinal)],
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
        KINDS.iter().find(|kind| kind.dimension[0].0 == target)
    }

    pub fn regular(&self) -> bool {
        self.prefix.is_empty()
    }

    pub fn descriptor(&'static self) -> TargetDescriptor {
        TargetDescriptor {
            dimensions: &self.dimension,
            comparable: self.regular(),
            views: &[],
            extras: &[],
        }
    }

    pub fn entries<'a>(
        &'static self,
        payload: &'a Value,
    ) -> impl Iterator<Item = (u64, &'a Value)> {
        let count = payload["episodecount"].as_u64().unwrap_or_default();
        let field = if self.regular() { "episodes" } else { "extras" };
        payload[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(move |episode| {
                let number = episode["number"].as_u64()?;
                if episode["episode_type"] != self.name || (self.regular() && number > count) {
                    return None;
                }
                Some((number, episode))
            })
    }
}

pub(super) fn regular(payload: &Value) -> impl Iterator<Item = (u64, &Value)> {
    KINDS[0].entries(payload)
}
