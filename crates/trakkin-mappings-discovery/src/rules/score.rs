use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Row};
use trakkin_mappings_language::{Identifier, NativeRef};
use trakkin_mappings_source::projection::MediaClass;

use super::{Tier, engine::Pair};
use crate::catalog::{Catalog, Side};

pub(crate) const TITLE: &str = "title";
const EQUAL: &str = "equal";
const NATIVE: &str = "native";
const ENGINE_FEATURES: [&str; 3] = [TITLE, EQUAL, NATIVE];

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Score {
    #[serde(default = "default_margin")]
    pub margin: f64,
    pub models: BTreeMap<MediaClass, Model>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub bias: f64,
    pub weights: BTreeMap<String, f64>,
    pub commit: f64,
    pub propose: f64,
}

pub(crate) struct Title {
    native: bool,
    normalized: String,
    grams: Vec<u64>,
}

pub(crate) struct Scored {
    pub pair: Pair,
    pub features: Vec<f64>,
}

fn default_margin() -> f64 {
    0.2
}

impl Score {
    pub fn features(&self) -> Vec<&str> {
        self.models
            .values()
            .next()
            .map(|model| model.weights.keys().map(String::as_str).collect())
            .unwrap_or_default()
    }

    pub(super) fn check(&self, rule: &Identifier) -> Result<()> {
        ensure!(
            (0.0..1.0).contains(&self.margin),
            "rule {rule} needs a margin between 0 and 1"
        );
        ensure!(!self.models.is_empty(), "rule {rule} scores without models");
        let features = self.features();
        ensure!(!features.is_empty(), "rule {rule} scores without weights");
        for name in &features {
            ensure!(
                name.parse::<Identifier>().is_ok(),
                "rule {rule} weighs invalid feature {name:?}"
            );
        }
        for (class, model) in &self.models {
            ensure!(
                model
                    .weights
                    .keys()
                    .map(String::as_str)
                    .eq(features.iter().copied()),
                "rule {rule} weighs different features for {class:?}; every model weighs the same features"
            );
            ensure!(
                0.0 < model.propose && model.propose <= model.commit && model.commit <= 1.0,
                "rule {rule} needs 0 < propose <= commit <= 1 for {class:?}"
            );
        }
        Ok(())
    }
}

impl Model {
    pub fn probability(&self, features: &[f64]) -> f64 {
        let logit = self.bias
            + self
                .weights
                .values()
                .zip(features)
                .map(|(weight, value)| weight * value)
                .sum::<f64>();
        1.0 / (1.0 + (-logit).exp())
    }
}

impl Title {
    pub(crate) fn new(normalized: &str, native: bool) -> Self {
        Self {
            native,
            normalized: normalized.to_owned(),
            grams: bigrams(normalized),
        }
    }
}

pub(crate) fn engine_feature(name: &str) -> bool {
    ENGINE_FEATURES.contains(&name)
}

pub(crate) async fn featurize(
    conn: &mut PgConnection,
    score: &Score,
    rows: Vec<(Pair, Vec<f64>)>,
) -> Result<Vec<Scored>> {
    let engine = score
        .features()
        .into_iter()
        .enumerate()
        .filter(|(_, name)| engine_feature(name))
        .collect::<Vec<_>>();
    let titles = if engine.is_empty() {
        HashMap::new()
    } else {
        let references = rows
            .iter()
            .flat_map(|(pair, _)| [pair.left.as_str(), pair.right.as_str()])
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        titles(conn, &references).await?
    };
    Ok(rows
        .into_iter()
        .map(|(pair, mut features)| {
            let (left, right) = (
                titles.get(pair.left.as_str()),
                titles.get(pair.right.as_str()),
            );
            for &(position, name) in &engine {
                features[position] = match name {
                    TITLE => similarity(left, right),
                    _ => equality(left, right, name == NATIVE),
                };
            }
            Scored { pair, features }
        })
        .collect())
}

async fn titles(
    conn: &mut PgConnection,
    references: &[&str],
) -> Result<HashMap<String, Vec<Title>>> {
    let mut titles = HashMap::<String, Vec<Title>>::new();
    for chunk in references.chunks(16_384) {
        let rows = sqlx::query(
            "SELECT item.reference, title.normalized, title.kind = 'native' AS native
             FROM ingestion.item
             INNER JOIN ingestion.item_title AS title
                 ON item.source = title.source AND item.key = title.key
             WHERE item.reference = any($1)",
        )
        .bind(chunk)
        .fetch_all(&mut *conn)
        .await?;
        for row in rows {
            titles
                .entry(row.try_get("reference")?)
                .or_default()
                .push(Title::new(
                    row.try_get("normalized")?,
                    row.try_get("native")?,
                ));
        }
    }
    Ok(titles)
}

fn bigrams(title: &str) -> Vec<u64> {
    let characters = title
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(u64::from)
        .collect::<Vec<_>>();
    let mut grams = match characters.as_slice() {
        [single] => vec![*single],
        _ => characters
            .windows(2)
            .map(|pair| (pair[0] << 32) | pair[1])
            .collect(),
    };
    grams.sort_unstable();
    grams.dedup();
    grams
}

pub(crate) fn equality(left: Option<&Vec<Title>>, right: Option<&Vec<Title>>, native: bool) -> f64 {
    let (Some(left), Some(right)) = (left, right) else {
        return 0.0;
    };
    let equal = left.iter().any(|a| {
        a.normalized.chars().count() >= 3
            && right
                .iter()
                .any(|b| a.normalized == b.normalized && (!native || (a.native && b.native)))
    });
    f64::from(u8::from(equal))
}

pub(crate) fn similarity(left: Option<&Vec<Title>>, right: Option<&Vec<Title>>) -> f64 {
    let (Some(left), Some(right)) = (left, right) else {
        return 0.0;
    };
    let mut best = 0.0f64;
    for a in left.iter().map(|title| &title.grams) {
        for b in right.iter().map(|title| &title.grams) {
            if a.is_empty() || b.is_empty() {
                continue;
            }
            let (mut i, mut j, mut shared) = (0, 0, 0);
            while i < a.len() && j < b.len() {
                match a[i].cmp(&b[j]) {
                    std::cmp::Ordering::Less => i += 1,
                    std::cmp::Ordering::Greater => j += 1,
                    std::cmp::Ordering::Equal => {
                        shared += 1;
                        i += 1;
                        j += 1;
                    }
                }
            }
            best = best.max(2.0 * f64::from(shared) / (a.len() + b.len()) as f64);
        }
    }
    best
}

pub(crate) fn choose(scored: Vec<(Pair, f64)>, margin: f64, catalog: &Catalog) -> Vec<(Pair, f64)> {
    let mut scored = scored;
    scored.sort_unstable_by(|(a, x), (b, y)| {
        (&a.left, &a.right)
            .cmp(&(&b.left, &b.right))
            .then_with(|| y.total_cmp(x))
            .then_with(|| a.fields.cmp(&b.fields))
    });
    scored.dedup_by(|(a, _), (b, _)| a.left == b.left && a.right == b.right);
    let mut sides = HashMap::<Side<'_>, Vec<f64>>::new();
    for (pair, probability) in &scored {
        for side in [
            catalog.side(&pair.left, &pair.right),
            catalog.side(&pair.right, &pair.left),
        ]
        .into_iter()
        .flatten()
        {
            sides.entry(side).or_default().push(*probability);
        }
    }
    let leaders = sides
        .into_iter()
        .map(|(side, mut probabilities)| {
            probabilities.sort_unstable_by(|a, b| b.total_cmp(a));
            let best = probabilities[0];
            let clear = probabilities
                .get(1)
                .is_none_or(|second| best > *second && best - second >= margin);
            (side, (best, clear))
        })
        .collect::<HashMap<_, _>>();
    let leads = |own: &NativeRef, other: &NativeRef, probability: f64| {
        catalog.side(own, other).is_none_or(|side| {
            leaders
                .get(&side)
                .is_some_and(|(best, clear)| *clear && *best == probability)
        })
    };
    let chosen = scored
        .iter()
        .map(|(pair, probability)| {
            leads(&pair.left, &pair.right, *probability)
                && leads(&pair.right, &pair.left, *probability)
        })
        .collect::<Vec<_>>();
    scored
        .into_iter()
        .zip(chosen)
        .filter_map(|(scored, chosen)| chosen.then_some(scored))
        .collect()
}

pub(crate) fn select(scored: Vec<Scored>, score: &Score, catalog: &Catalog) -> Vec<Pair> {
    let model = |pair: &Pair| {
        catalog
            .media_class(&pair.left, &pair.right)
            .and_then(|class| score.models.get(&class))
    };
    let probable = scored
        .into_iter()
        .filter_map(|scored| {
            let probability = model(&scored.pair)?.probability(&scored.features);
            Some((scored.pair, probability))
        })
        .collect();
    choose(probable, score.margin, catalog)
        .into_iter()
        .filter_map(|(mut pair, probability)| {
            let model = model(&pair)?;
            pair.tier = if probability >= model.commit {
                Tier::Commit
            } else if probability >= model.propose {
                Tier::Propose
            } else {
                return None;
            };
            pair.confidence = Some((probability * 100.0).floor() as i64);
            Some(pair)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use trakkin_mappings_source::projection::Shape;

    use super::*;
    use crate::{catalog::Catalog, rules::Tier, testing::*};

    #[test]
    fn scored_pairs_keep_clear_leaders_and_grade_by_probability() {
        let titles = |titles: &[(&str, bool)]| {
            titles
                .iter()
                .map(|(title, native)| Title::new(title, *native))
                .collect::<Vec<_>>()
        };
        let (abcd, wxyz) = (
            titles(&[("abcd", true)]),
            titles(&[("wxyz", false), ("abcd", false)]),
        );
        assert_eq!(similarity(Some(&abcd), Some(&abcd)), 1.0);
        assert_eq!(
            similarity(Some(&abcd), Some(&titles(&[("wxyz", true)]))),
            0.0
        );
        assert_eq!(similarity(Some(&abcd), None), 0.0);
        assert_eq!(equality(Some(&abcd), Some(&wxyz), false), 1.0);
        assert_eq!(equality(Some(&abcd), Some(&wxyz), true), 0.0);
        assert_eq!(equality(Some(&abcd), Some(&abcd), true), 1.0);
        let pair = |left: &str, right: &str| Pair {
            left: left.parse().unwrap(),
            right: right.parse().unwrap(),
            fields: Arc::from([]),
            tier: Tier::Propose,
            confidence: None,
        };
        let chosen = choose(
            vec![
                (pair("a://1", "b://1"), 0.88),
                (pair("a://1", "b://1"), 0.95),
                (pair("a://1", "b://2"), 0.6),
                (pair("a://2", "b://3"), 0.8),
                (pair("a://2", "b://4"), 0.7),
                (pair("a://3", "b://5"), 0.4),
                (pair("a://4", "b://2"), 0.9),
                (pair("a://5", "c://series/1"), 0.9),
                (pair("a://6", "c://series/1"), 0.88),
                (pair("a://7", "c://film/7"), 0.95),
                (pair("a://7", "c://series/1"), 0.93),
            ],
            0.2,
            &Catalog::new(
                [
                    "a://1",
                    "a://2",
                    "a://3",
                    "a://4",
                    "a://5",
                    "a://6",
                    "a://7",
                    "b://1",
                    "b://2",
                    "b://3",
                    "b://4",
                    "b://5",
                    "c://film/7",
                ]
                .into_iter()
                .map(|root| item(root, Shape::Run, Some(2)))
                .chain([item("c://series/1", Shape::Container, Some(24))])
                .collect(),
            ),
        )
        .into_iter()
        .filter(|(_, probability)| *probability >= 0.5)
        .map(|(pair, _)| (pair.left.to_string(), pair.right.to_string()))
        .collect::<Vec<_>>();
        assert_eq!(
            chosen,
            [
                ("a://1".to_owned(), "b://1".to_owned()),
                ("a://4".to_owned(), "b://2".to_owned()),
                ("a://5".to_owned(), "c://series/1".to_owned()),
                ("a://6".to_owned(), "c://series/1".to_owned()),
                ("a://7".to_owned(), "c://film/7".to_owned()),
                ("a://7".to_owned(), "c://series/1".to_owned())
            ]
        );
    }
}
