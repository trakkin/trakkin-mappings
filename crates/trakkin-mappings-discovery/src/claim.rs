use std::{cmp::Reverse, sync::Arc};

use trakkin_mappings_language::Argument;

use crate::{
    catalog::Catalog,
    extent::Extent,
    rules::{Rule, Tier},
    statement::{self, axis, quote},
};

#[derive(Clone)]
pub(crate) struct Claim {
    pub a: usize,
    pub b: usize,
    pub rule: Arc<Rule>,
    pub fields: Arc<[Argument]>,
    pub tier: Tier,
    pub extent: Extent,
}

impl Claim {
    pub fn text(&self, catalog: &Catalog) -> String {
        let (a, b) = (
            &catalog.rows[self.a].reference,
            &catalog.rows[self.b].reference,
        );
        let (left, operator, right) = match &self.extent {
            Extent::Contained => (quote(a.as_str()), "=>", quote(b.as_str())),
            Extent::Whole => (quote(a.as_str()), "<=>", quote(b.as_str())),
            Extent::Ordinal { target, end } => {
                (axis(a, target, *end), "<=>", axis(b, target, *end))
            }
        };
        statement::discovered(&self.rule.name, &self.fields, &left, operator, &right)
    }

    pub fn published(&self) -> Tier {
        match self.extent {
            Extent::Contained => Tier::Propose,
            _ => self.tier,
        }
    }

    pub fn rank(&self) -> (Tier, Reverse<u8>, Reverse<i64>) {
        (
            self.published(),
            Reverse(self.extent.specificity()),
            Reverse(self.rule.priority),
        )
    }
}

pub(crate) fn order(claims: &mut [Claim]) {
    claims.sort_unstable_by(|x, y| {
        (x.rank(), &x.rule.name, x.a, x.b, &x.extent, &x.fields).cmp(&(
            y.rank(),
            &y.rule.name,
            y.a,
            y.b,
            &y.extent,
            &y.fields,
        ))
    });
}
