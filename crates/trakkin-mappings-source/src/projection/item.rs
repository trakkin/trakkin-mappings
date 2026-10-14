use std::collections::BTreeMap;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use trakkin_mappings_language::{Identifier, NativeRef};
use unicode_normalization::UnicodeNormalization;

use super::{
    DimensionRole, MediaClass, Observation, RelationKind, TitleKind, native_parts, structure_hash,
};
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
    pub kind: TitleKind,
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
    pub last_date: Option<String>,
    pub structure_hash: String,
    pub facts: Map<String, Value>,
    pub titles: Vec<ItemTitle>,
    pub targets: BTreeMap<Identifier, ItemTarget>,
    pub links: Vec<Link>,
    pub relations: Vec<ItemRelation>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct ItemRelation {
    pub kind: RelationKind,
    pub label: String,
    pub reference: NativeRef,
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
                .any(|(_, role)| matches!(role, DimensionRole::Segment | DimensionRole::View))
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
            last_date: self.last_date.clone(),
            structure_hash: structure_hash(projection, self, record)?,
            facts: self.facts.clone(),
            titles: self
                .titles
                .iter()
                .filter(|title| title.text.len() <= 256 && !title.text.contains('\0'))
                .take(32)
                .map(|title| ItemTitle {
                    kind: title.kind,
                    text: title.text.to_owned(),
                    normalized: matching_title(title.text),
                })
                .filter(|title| !title.normalized.is_empty())
                .collect(),
            targets,
            links: self.links.clone(),
            relations: self
                .relations
                .iter()
                .map(|r| ItemRelation {
                    kind: r.normalized,
                    label: r.kind.into(),
                    reference: r.reference.clone(),
                })
                .collect(),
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
