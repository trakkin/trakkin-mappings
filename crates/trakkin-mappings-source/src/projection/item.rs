use std::collections::BTreeMap;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use trakkin_mappings_language::{Identifier, NativeRef};
use unicode_normalization::UnicodeNormalization;

use super::{DimensionRole, MediaClass, Observation, native_parts};
use crate::storage::Record;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Single,
    Run,
    Container,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct ItemTarget {
    pub count: Option<u64>,
    pub comparable: bool,
    pub shape: Shape,
    pub complete: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct ItemTitle {
    pub text: String,
    pub normalized: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
pub struct Link {
    pub reference: NativeRef,
    pub field: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Item {
    pub reference: NativeRef,
    pub kind: String,
    pub media_class: MediaClass,
    pub shape: Shape,
    pub parent: Option<NativeRef>,
    pub first_date: Option<String>,
    pub titles: Vec<ItemTitle>,
    pub targets: BTreeMap<Identifier, ItemTarget>,
    pub links: Vec<Link>,
}

impl Observation<'_> {
    pub fn item(&self, record: &Record) -> Result<Option<Item>> {
        let (Some(media_class), Some(kind)) = (self.media_class.clone(), self.kind) else {
            return Ok(None);
        };
        let projection = native_parts(self.reference)?.0.projection;
        let mut targets = BTreeMap::new();
        let mut shape = Shape::Single;
        for &target in self.targets {
            let Some(descriptor) = projection.target(kind, target) else {
                continue;
            };
            let target_shape = if descriptor
                .dimensions
                .iter()
                .any(|(_, role)| *role == DimensionRole::Segment)
            {
                Shape::Container
            } else {
                Shape::Run
            };
            if shape == Shape::Single || target_shape == Shape::Container {
                shape = target_shape;
            }
            targets.insert(
                target.parse()?,
                ItemTarget {
                    shape: target_shape,
                    count: projection.observed_count(self, record, target),
                    comparable: descriptor.comparable,
                    complete: projection.complete(self, target),
                },
            );
        }
        Ok(Some(Item {
            reference: self.reference.clone(),
            kind: kind.into(),
            media_class,
            shape,
            parent: self.parent.clone(),
            first_date: self.first_date.clone(),
            titles: self
                .titles
                .iter()
                .filter(|title| title.len() <= 256 && !title.contains('\0'))
                .take(32)
                .map(|title| ItemTitle {
                    text: (*title).to_owned(),
                    normalized: matching_title(title),
                })
                .filter(|title| !title.normalized.is_empty())
                .collect(),
            targets,
            links: self.links.clone(),
        }))
    }
}

pub fn matching_title(title: &str) -> String {
    title
        .nfkc()
        .collect::<String>()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::matching_title;

    #[test]
    fn matching_titles_fold_compatibility_forms() {
        assert_eq!(
            matching_title("小３アシベ ＱＱゴマちゃん"),
            matching_title("小3アシベ QQゴマちゃん")
        );
        assert_eq!(
            matching_title("Attack on Titan: Part 2"),
            "attack on titan part 2"
        );
        assert_eq!(matching_title("ｶﾞﾝﾀﾞﾑ"), "ガンダム");
    }
}
