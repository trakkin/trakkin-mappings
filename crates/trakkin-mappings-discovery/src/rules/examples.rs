use serde::Serialize;

use super::{Expectation, RuleSet, engine::RuleRun};
use crate::{
    catalog::Catalog,
    pairs::{self, Outcome},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Observed {
    Match,
    OutsideCatalog,
    NoMatch,
}

#[derive(Debug, Serialize)]
pub struct ExampleOutcome {
    pub rule: String,
    pub pair: [String; 2],
    pub expected: Expectation,
    pub observed: Observed,
    pub passed: bool,
}

pub(crate) fn check_examples(
    ruleset: &RuleSet,
    catalog: &Catalog,
    runs: &[RuleRun],
) -> Vec<ExampleOutcome> {
    ruleset
        .examples
        .iter()
        .map(|example| {
            let [first, second] = &example.pair;
            let run = runs
                .iter()
                .find(|run| run.rule.name == example.rule)
                .expect("examples name loaded rules");
            let observed = run
                .pairs
                .iter()
                .find(|pair| {
                    (&pair.left, &pair.right) == (first, second)
                        || (&pair.left, &pair.right) == (second, first)
                })
                .map_or(Observed::NoMatch, |pair| {
                    match pairs::claim(catalog, run, pair) {
                        Outcome::Claimed(_) => Observed::Match,
                        Outcome::Incomparable => Observed::NoMatch,
                        Outcome::OutsideCatalog => Observed::OutsideCatalog,
                    }
                });
            ExampleOutcome {
                rule: example.rule.to_string(),
                pair: [first.to_string(), second.to_string()],
                expected: example.expect,
                observed,
                passed: (observed == Observed::Match) == (example.expect == Expectation::Match),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use trakkin_mappings_source::projection::Shape;

    use super::*;
    use crate::{
        catalog::Catalog,
        rules::{Example, Expectation, RuleSet},
        testing::*,
    };

    #[test]
    fn examples_report_what_each_rule_kept() {
        let catalog = Catalog::new(vec![
            item("a://show/1", Shape::Run, Some(5)),
            item("b://show/1", Shape::Run, Some(5)),
            item("a://film/1", Shape::Single, None),
            item("d://film/1", Shape::Single, None),
            item("d://film/2", Shape::Single, None),
        ]);
        let runs = [run(
            rule("bounded"),
            &[
                ("a://show/1", "b://show/1"),
                ("a://film/1", "d://film/1"),
                ("a://film/1", "d://film/2"),
                ("a://film/1", "z://missing/1"),
            ],
        )];
        let example = |pair: [&str; 2], expect| Example {
            rule: "bounded".parse().unwrap(),
            expect,
            pair: pair.map(|reference| reference.parse().unwrap()),
            reason: None,
        };
        let ruleset = RuleSet {
            rebuild: false,
            as_of: chrono::NaiveDate::default(),
            date_match_tags: Vec::new(),
            rules: runs.iter().map(|run| run.rule.clone()).collect(),
            examples: vec![
                example(["b://show/1", "a://show/1"], Expectation::Match),
                example(["a://film/1", "d://film/1"], Expectation::Match),
                example(["a://film/1", "z://missing/1"], Expectation::Match),
                example(["a://film/1", "b://show/1"], Expectation::NoMatch),
            ],
            audit: Vec::new(),
            files: Default::default(),
        };
        let outcomes = check_examples(&ruleset, &catalog, &runs)
            .into_iter()
            .map(|outcome| (outcome.observed, outcome.passed))
            .collect::<Vec<_>>();
        assert_eq!(
            outcomes,
            [
                (Observed::Match, true),
                (Observed::Match, true),
                (Observed::OutsideCatalog, false),
                (Observed::NoMatch, true),
            ]
        );
    }
}
