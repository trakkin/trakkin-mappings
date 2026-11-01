use std::{sync::Arc, time::Duration};

use trakkin_mappings_language::Argument;
use trakkin_mappings_source::projection::{ItemTarget, Shape};

use crate::{
    catalog::Item,
    rules::{
        Rule, Strategy, Tier,
        engine::{Pair, RuleRun},
    },
};

pub(crate) fn item(root: &str, shape: Shape, episodes: Option<u64>) -> Item {
    let target_shape = if shape == Shape::Container {
        Shape::Container
    } else {
        Shape::Run
    };
    Item {
        reference: root.parse().unwrap(),
        kind: "work".into(),
        media_class: "video".parse().unwrap(),
        shape,
        first_date: "2025-01-01".parse().ok(),
        targets: episodes
            .map(|count| {
                (
                    "episode".parse().unwrap(),
                    ItemTarget {
                        count: Some(count),
                        comparable: true,
                        shape: target_shape,
                        complete: true,
                    },
                )
            })
            .into_iter()
            .collect(),
        names: vec![],
        sequence: vec![],
    }
}

pub(crate) fn ongoing(root: &str, episodes: Option<u64>) -> Item {
    let mut item = item(root, Shape::Run, Some(0));
    item.targets[0].1.count = episodes;
    item.targets[0].1.complete = false;
    item
}

pub(crate) fn rule(name: &str) -> Arc<Rule> {
    Arc::new(Rule {
        name: name.parse().unwrap(),
        strategy: Strategy::Pairs {
            query: String::new(),
        },
        between: None,
        score: None,
        priority: 50,
        timeout: Duration::from_secs(1),
    })
}

pub(crate) fn run(rule: Arc<Rule>, pairs: &[(&str, &str)]) -> RuleRun {
    tiered(rule, Tier::Commit, pairs)
}

pub(crate) fn tiered(rule: Arc<Rule>, tier: Tier, pairs: &[(&str, &str)]) -> RuleRun {
    RuleRun {
        rule,
        pairs: pairs
            .iter()
            .map(|(left, right)| Pair {
                left: left.parse().unwrap(),
                right: right.parse().unwrap(),
                fields: Arc::from([Argument::Identifier("first_release".parse().unwrap())]),
                tier,
                confidence: None,
            })
            .collect(),
        elapsed: Duration::ZERO,
    }
}
