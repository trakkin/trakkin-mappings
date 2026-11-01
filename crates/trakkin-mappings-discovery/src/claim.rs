use std::{cmp::Reverse, sync::Arc};

use trakkin_mappings_language::{Argument, Relation};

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
    pub confidence: Option<i64>,
    pub priority: i64,
    pub extent: Extent,
    pub bundle: Option<Arc<str>>,
    pub follows: bool,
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
            Extent::Statement {
                left,
                relation,
                right,
            } => (
                left.clone(),
                match relation {
                    Relation::Eq => "<=>",
                    Relation::Implies => "=>",
                },
                right.clone(),
            ),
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
            Reverse(self.priority),
        )
    }
}

pub(crate) fn order(claims: &mut [Claim]) {
    claims.sort_unstable_by(|x, y| {
        (
            x.rank(),
            &x.rule.name,
            x.a,
            x.b,
            &x.bundle,
            &x.extent,
            &x.fields,
        )
            .cmp(&(
                y.rank(),
                &y.rule.name,
                y.a,
                y.b,
                &y.bundle,
                &y.extent,
                &y.fields,
            ))
    });
}

#[cfg(test)]
mod tests {
    use trakkin_mappings_source::projection::Shape;

    use super::*;
    use crate::testing::{item, rule};

    #[test]
    fn statements_render_either_relation_with_their_evidence() {
        let catalog = Catalog::new(vec![
            item("a://show/1", Shape::Run, Some(2)),
            item("b://series/1", Shape::Container, Some(4)),
        ]);
        let claim = |relation| Claim {
            a: 0,
            b: 1,
            rule: rule("structure"),
            fields: Arc::from([]),
            tier: Tier::Commit,
            confidence: None,
            priority: 40,
            extent: Extent::Statement {
                left: "a://show/1".into(),
                relation,
                right: "b://series/1 :: season(season=1)".into(),
            },
            bundle: None,
            follows: false,
        };
        assert!(
            claim(Relation::Implies)
                .text(&catalog)
                .ends_with("a://show/1 => b://series/1 :: season(season=1)\n")
        );
        assert!(
            claim(Relation::Eq)
                .text(&catalog)
                .ends_with("a://show/1 <=> b://series/1 :: season(season=1)\n")
        );
    }
}
