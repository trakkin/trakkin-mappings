use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::Serialize;
use trakkin_mappings_corpus::Snapshot;
use trakkin_mappings_language::{Argument, Identifier, NativeRef, Polarity};
use trakkin_mappings_source::projection::{MediaClass, Shape};

use super::{
    Model, RuleSet, Score,
    audit::Judgement,
    engine::Pair,
    score::{Scored, choose},
};
use crate::catalog::Catalog;

#[derive(Clone, Debug, Serialize)]
pub struct Threshold {
    pub probability: f64,
    pub selected: usize,
    pub labelled: usize,
    pub correct: usize,
    pub precision: Option<f64>,
    pub unlabelled: usize,
    pub audited: usize,
    pub audited_correct: usize,
    pub audited_precision: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct Calibration {
    pub rule: String,
    pub candidates: usize,
    pub positives: usize,
    pub negatives: usize,
    pub excluded_self_labels: usize,
    pub withheld_candidates: usize,
    pub audit_uncertain: usize,
    pub audit_uncovered: usize,
    pub score: Score,
    pub thresholds: BTreeMap<String, Vec<Threshold>>,
    pub unlabelled: BTreeMap<String, Vec<Band>>,
    pub wrong: BTreeMap<String, Vec<(String, String, f64)>>,
}

#[derive(Debug, Serialize)]
pub struct Band {
    pub from: f64,
    pub count: usize,
    pub samples: Vec<(String, String, f64)>,
}

pub(crate) fn calibrate(
    rule: &Identifier,
    current: &Score,
    scored: Vec<Scored>,
    snapshot: &Snapshot,
    catalog: &Catalog,
    rules: &RuleSet,
) -> Calibration {
    let reserved = reserved_roots(rules, snapshot, catalog);
    let withheld = |pair: &Pair| reserved.contains(&pair.left) || reserved.contains(&pair.right);
    let withheld_candidates = scored.iter().filter(|s| withheld(&s.pair)).count();
    let audited = &rules.audit;
    let audit_uncertain = audited
        .iter()
        .filter(|entry| &entry.rule == rule && entry.verdict == Judgement::Uncertain)
        .count();
    let verdicts = audited
        .iter()
        .filter(|entry| &entry.rule == rule && entry.verdict != Judgement::Uncertain)
        .map(|entry| (entry.pair.clone(), entry.verdict == Judgement::Correct))
        .collect::<HashMap<_, _>>();
    let verdict = |pair: &Pair| {
        let key = if pair.left <= pair.right {
            [pair.left.clone(), pair.right.clone()]
        } else {
            [pair.right.clone(), pair.left.clone()]
        };
        verdicts.get(&key).copied()
    };
    let mut excluded = HashSet::new();
    let mut counterparts = HashMap::<&NativeRef, BTreeSet<NativeRef>>::new();
    for scored in &scored {
        for root in [&scored.pair.left, &scored.pair.right] {
            counterparts.entry(root).or_insert_with(|| {
                snapshot
                    .by_reference(root, None, usize::MAX)
                    .filter(|(id, row)| {
                        let generated = row
                            .record
                            .metadata()
                            .annotation(trakkin_mappings_corpus::DISCOVERED)
                            .and_then(|a| a.arguments.first());
                        if matches!(generated,Some(Argument::Identifier(name)) if name==rule) {
                            excluded.insert(*id);
                            return false;
                        }
                        row.record.statement().operator.polarity == Polarity::Assert
                    })
                    .flat_map(|(_, row)| {
                        row.record
                            .statement()
                            .selections()
                            .map(|selection| selection.root.clone())
                            .collect::<Vec<_>>()
                    })
                    .filter(|other| other != root)
                    .collect()
            });
        }
    }
    let container = |reference: &NativeRef| catalog.shape(reference) == Some(Shape::Container);
    let label = |pair: &Pair| {
        if withheld(pair) {
            return None;
        }
        let mut contradicted = false;
        for (own, other) in [(&pair.left, &pair.right), (&pair.right, &pair.left)] {
            if catalog.side(own, other).is_none() {
                continue;
            }
            let known = counterparts
                .get(own)
                .into_iter()
                .flatten()
                .filter(|candidate| {
                    candidate.namespace() == other.namespace()
                        && container(candidate) == container(other)
                })
                .collect::<Vec<_>>();
            if known.contains(&other) {
                return Some(true);
            }
            contradicted |= !known.is_empty();
        }
        contradicted.then_some(false)
    };
    let labels = scored
        .iter()
        .map(|scored| label(&scored.pair))
        .collect::<Vec<_>>();
    let features = current.features();
    let mut classes = BTreeMap::<MediaClass, Vec<(Scored, Option<bool>)>>::new();
    for (scored, label) in scored.into_iter().zip(labels) {
        if let Some(class) = catalog.media_class(&scored.pair.left, &scored.pair.right) {
            classes.entry(class).or_default().push((scored, label));
        }
    }
    let mut models = BTreeMap::new();
    let (mut candidates, mut positives, mut negatives) = (0, 0, 0);
    let mut outcome = HashMap::new();
    let mut probable = Vec::new();
    for (class, examples) in classes {
        let Some(model) = fit(&features, &examples).or_else(|| current.models.get(&class).cloned())
        else {
            continue;
        };
        candidates += examples.len();
        positives += examples
            .iter()
            .filter(|(_, label)| *label == Some(true))
            .count();
        negatives += examples
            .iter()
            .filter(|(_, label)| *label == Some(false))
            .count();
        for (scored, label) in examples {
            let probability = model.probability(&scored.features);
            outcome.insert(
                (scored.pair.left.clone(), scored.pair.right.clone()),
                (class.clone(), label),
            );
            probable.push((scored.pair, probability));
        }
        models.insert(class, model);
    }
    let group = |pair: &Pair| {
        let (a, b) = (pair.left.namespace(), pair.right.namespace());
        format!("{} \u{2194} {}", a.min(b), a.max(b))
    };
    let chosen = choose(probable, current.margin, catalog)
        .into_iter()
        .map(|(pair, probability)| {
            let (class, label) = &outcome[&(pair.left.clone(), pair.right.clone())];
            let class = class.to_string();
            let group = format!("{class} {}", group(&pair));
            (pair, probability, class, group, *label)
        })
        .collect::<Vec<_>>();
    let matched = chosen
        .iter()
        .filter(|(pair, ..)| verdict(pair).is_some())
        .count();
    let audit_uncovered = verdicts.len().saturating_sub(matched);
    let mut thresholds = BTreeMap::<String, Vec<Threshold>>::new();
    for threshold in [0.5, 0.6, 0.7, 0.8, 0.85, 0.9, 0.93, 0.95, 0.97, 0.99] {
        let mut tallies = BTreeMap::<&str, [usize; 5]>::new();
        for (pair, probability, class, group, label) in &chosen {
            if *probability < threshold {
                continue;
            }
            let audited = verdict(pair);
            for key in [class.as_str(), group.as_str()] {
                let tally = tallies.entry(key).or_default();
                tally[0] += 1;
                tally[1] += usize::from(label.is_some());
                tally[2] += usize::from(*label == Some(true));
                tally[3] += usize::from(audited.is_some());
                tally[4] += usize::from(audited == Some(true));
            }
        }
        for (key, [selected, labelled, correct, audited, audited_correct]) in tallies {
            thresholds
                .entry(key.to_owned())
                .or_default()
                .push(Threshold {
                    probability: threshold,
                    selected,
                    labelled,
                    correct,
                    precision: (labelled > 0).then(|| correct as f64 / labelled as f64),
                    unlabelled: selected - labelled,
                    audited,
                    audited_correct,
                    audited_precision: (audited > 0)
                        .then(|| audited_correct as f64 / audited as f64),
                });
        }
    }
    for (class, model) in &mut models {
        if let Some(current) = current.models.get(class) {
            model.commit = current.commit;
            model.propose = current.propose;
        }
    }
    let mut unlabelled = BTreeMap::<String, Vec<(String, String, f64)>>::new();
    let mut wrong = BTreeMap::<String, Vec<(String, String, f64)>>::new();
    for (pair, probability, _, group, label) in chosen {
        if probability < 0.5 {
            continue;
        }
        let sample = (pair.left.to_string(), pair.right.to_string(), probability);
        match label {
            None => unlabelled.entry(group).or_default().push(sample),
            Some(false) if probability >= 0.85 => {
                let samples = wrong.entry(group).or_default();
                if samples.len() < 12 {
                    samples.push(sample);
                }
            }
            Some(_) => {}
        }
    }
    let bounds = [0.5, 0.7, 0.85, 0.95, 0.99, f64::INFINITY];
    let sampled = unlabelled
        .into_iter()
        .map(|(key, mut pairs)| {
            pairs.sort_by(|a, b| a.2.total_cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
            let bands = bounds
                .windows(2)
                .map(|band| {
                    let within = pairs
                        .iter()
                        .filter(|(_, _, probability)| (band[0]..band[1]).contains(probability))
                        .collect::<Vec<_>>();
                    Band {
                        from: band[0],
                        count: within.len(),
                        samples: within
                            .iter()
                            .step_by((within.len() / 8).max(1))
                            .take(8)
                            .map(|sample| (*sample).clone())
                            .collect(),
                    }
                })
                .collect();
            (key, bands)
        })
        .collect();
    Calibration {
        rule: rule.to_string(),
        candidates,
        positives,
        negatives,
        excluded_self_labels: excluded.len(),
        withheld_candidates,
        audit_uncertain,
        audit_uncovered,
        score: Score {
            margin: current.margin,
            models,
        },
        thresholds,
        unlabelled: sampled,
        wrong,
    }
}

fn reserved_roots(rules: &RuleSet, snapshot: &Snapshot, catalog: &Catalog) -> HashSet<NativeRef> {
    let mut pending = rules
        .audit
        .iter()
        .flat_map(|audit| &audit.pair)
        .chain(rules.examples.iter().flat_map(|example| &example.pair))
        .cloned()
        .collect::<Vec<_>>();
    let mut sequence = HashMap::<&NativeRef, Vec<&NativeRef>>::new();
    for row in &catalog.rows {
        for other in &row.sequence {
            sequence.entry(other).or_default().push(&row.reference);
            sequence.entry(&row.reference).or_default().push(other);
        }
    }
    let mut reserved = HashSet::new();
    while let Some(root) = pending.pop() {
        if !reserved.insert(root.clone()) {
            continue;
        }
        pending.extend(sequence.get(&root).into_iter().flatten().copied().cloned());
        for (_, row) in snapshot.by_reference(&root, None, usize::MAX) {
            pending.extend(row.record.statement().selections().map(|s| s.root.clone()));
        }
    }
    reserved
}

fn fit(features: &[&str], examples: &[(Scored, Option<bool>)]) -> Option<Model> {
    let cell = |scored: &Scored, label: bool| {
        let (a, b) = (scored.pair.left.namespace(), scored.pair.right.namespace());
        (a.min(b).to_owned(), a.max(b).to_owned(), label)
    };
    let mut cells = HashMap::<_, f64>::new();
    for (scored, label) in examples {
        if let Some(label) = label {
            *cells.entry(cell(scored, *label)).or_default() += 1.0;
        }
    }
    let total = cells.values().sum::<f64>();
    let examples = examples
        .iter()
        .filter_map(|(scored, label)| {
            label.map(|label| {
                let weight = total / (cells.len() as f64 * cells[&cell(scored, label)]);
                (&scored.features, f64::from(u8::from(label)), weight)
            })
        })
        .collect::<Vec<_>>();
    if examples.is_empty() {
        return None;
    }
    let width = features.len();
    let count = examples.len() as f64;
    let mean = (0..width)
        .map(|i| examples.iter().map(|(x, _, _)| x[i]).sum::<f64>() / count)
        .collect::<Vec<_>>();
    let deviation = (0..width)
        .map(|i| {
            let variance = examples
                .iter()
                .map(|(x, _, _)| (x[i] - mean[i]).powi(2))
                .sum::<f64>()
                / count;
            variance.sqrt().max(1e-9)
        })
        .collect::<Vec<_>>();
    let mut weights = vec![0.0; width];
    let mut bias = 0.0;
    for _ in 0..400 {
        let mut gradient = vec![0.0; width];
        let mut bias_gradient = 0.0;
        for (x, y, weight) in &examples {
            let logit = bias
                + (0..width)
                    .map(|i| weights[i] * (x[i] - mean[i]) / deviation[i])
                    .sum::<f64>();
            let error = (1.0 / (1.0 + (-logit).exp()) - y) * weight;
            for i in 0..width {
                gradient[i] += error * (x[i] - mean[i]) / deviation[i];
            }
            bias_gradient += error;
        }
        for i in 0..width {
            weights[i] -= 0.5 * (gradient[i] / count + 1e-3 * weights[i]);
        }
        bias -= 0.5 * bias_gradient / count;
    }
    let raw = (0..width)
        .map(|i| weights[i] / deviation[i])
        .collect::<Vec<_>>();
    let raw_bias = bias - (0..width).map(|i| raw[i] * mean[i]).sum::<f64>();
    let round = |value: f64| (value * 1000.0).round() / 1000.0;
    Some(Model {
        bias: round(raw_bias),
        weights: features
            .iter()
            .map(|name| (*name).to_owned())
            .zip(raw.into_iter().map(round))
            .collect(),
        commit: 1.0,
        propose: 1.0,
    })
}
