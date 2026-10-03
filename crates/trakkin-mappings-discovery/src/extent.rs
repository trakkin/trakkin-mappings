use trakkin_mappings_language::{Identifier, Relation};
use trakkin_mappings_source::projection::{ItemTarget, Shape};

use crate::catalog::Item;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Extent {
    Contained,
    Whole,
    Ordinal {
        target: Identifier,
        end: Option<u64>,
    },
    Statement {
        left: String,
        relation: Relation,
        right: String,
    },
}

impl Extent {
    pub fn specificity(&self) -> u8 {
        match self {
            Self::Contained => 0,
            Self::Whole => 1,
            Self::Ordinal { .. } => 2,
            Self::Statement { .. } => 3,
        }
    }
}

pub(crate) fn between(left: &Item, right: &Item) -> Vec<Extent> {
    let mut ordinals = Vec::new();
    for (target, l) in &left.targets {
        let Some(r) = right.target(target) else {
            continue;
        };
        if l.shape != Shape::Run
            || r.shape != Shape::Run
            || !l.comparable
            || !r.comparable
            || !left.comparable(right, Some(target))
            || l.count.is_none()
            || r.count.is_none()
        {
            continue;
        }
        if let Some(end) = span(l, r) {
            ordinals.push(Extent::Ordinal {
                target: target.clone(),
                end,
            });
        }
    }
    let level = left.shape == right.shape || (left.whole() && right.whole());
    (level && left.comparable(right, None))
        .then_some(Extent::Whole)
        .into_iter()
        .chain(ordinals)
        .collect()
}

fn final_count(target: &ItemTarget) -> Option<u64> {
    target
        .complete
        .then_some(target.count)
        .flatten()
        .filter(|&count| count > 0)
}

pub(crate) fn admits(target: &ItemTarget, end: Option<u64>) -> bool {
    match end {
        Some(end) => target.count == Some(end),
        None => final_count(target).is_none(),
    }
}

pub(crate) fn span(left: &ItemTarget, right: &ItemTarget) -> Option<Option<u64>> {
    match (final_count(left), final_count(right)) {
        (Some(a), Some(b)) => (a == b).then_some(Some(a)),
        (Some(end), None) => grows_toward(right, end),
        (None, Some(end)) => grows_toward(left, end),
        (None, None) => Some(None),
    }
}

fn grows_toward(target: &ItemTarget, end: u64) -> Option<Option<u64>> {
    match target.count {
        Some(count) if count > end => None,
        Some(count) if count == end => Some(Some(end)),
        _ => Some(None),
    }
}
