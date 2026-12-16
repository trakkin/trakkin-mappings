pub(crate) mod audit;
pub(crate) mod calibrate;
pub(crate) mod engine;
pub(crate) mod examples;
pub(crate) mod score;

pub use score::{Model, Score};

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    str::FromStr,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use trakkin_mappings_language::{Digest, Identifier, Namespace, NativeRef, domain_digest};

use audit::Audited;

pub const ENGINE: u32 = 1;
const REGISTRY: &str = "rules.toml";
const EXAMPLES: &str = "examples.toml";
const AUDIT: &str = "audit.toml";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Commit,
    Propose,
}

#[derive(Debug)]
pub struct Rule {
    pub name: Identifier,
    pub strategy: Strategy,
    pub between: Option<[Namespace; 2]>,
    pub score: Option<Score>,
    pub priority: i64,
    pub timeout: Duration,
}

#[derive(Debug)]
pub enum Strategy {
    Pairs { query: String },
    Align,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Pairs,
    Align,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Expectation {
    Match,
    NoMatch,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Example {
    pub rule: Identifier,
    pub expect: Expectation,
    pub pair: [NativeRef; 2],
    #[serde(default)]
    pub reason: Option<String>,
}

pub struct RuleSet {
    pub rebuild: bool,
    pub as_of: chrono::NaiveDate,
    pub date_match_tags: Vec<Identifier>,
    pub rules: Vec<Arc<Rule>>,
    pub examples: Vec<Example>,
    pub audit: Vec<Audited>,
    pub files: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    engine: u32,
    #[serde(default)]
    date_match_tags: Vec<Identifier>,
    rules: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: Identifier,
    strategy: Kind,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    between: Option<[Namespace; 2]>,
    #[serde(default)]
    score: Option<Score>,
    priority: i64,
    #[serde(default)]
    timeout_seconds: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Examples {
    #[serde(default)]
    examples: Vec<Example>,
}

impl FromStr for Tier {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "commit" => Ok(Self::Commit),
            "propose" => Ok(Self::Propose),
            _ => bail!("invalid discovery tier {value:?}, expected commit or propose"),
        }
    }
}

impl Rule {
    pub fn query(&self) -> Option<&str> {
        match &self.strategy {
            Strategy::Pairs { query } => Some(query),
            Strategy::Align => None,
        }
    }

    pub fn admits(&self, left: &NativeRef, right: &NativeRef) -> bool {
        self.between.as_ref().is_none_or(|[a, b]| {
            let (l, r) = (left.namespace(), right.namespace());
            (l == a.as_str() && r == b.as_str()) || (l == b.as_str() && r == a.as_str())
        })
    }
}

impl RuleSet {
    pub fn load(directory: &Path) -> Result<Self> {
        Self::read(|name| match std::fs::read_to_string(directory.join(name)) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(match name {
                "generic/identifier.sql" => {
                    Some(include_str!("../../generic/identifier.sql").into())
                }
                "generic/match.sql" => Some(include_str!("../../generic/match.sql").into()),
                _ => None,
            }),
            Err(error) => Err(error).with_context(|| format!("read {name}")),
        })
        .with_context(|| format!("Load discovery rules from {}", directory.display()))
    }

    pub fn digest(&self) -> Digest {
        let mut framed = Vec::new();
        for (path, text) in &self.files {
            for part in [path.as_bytes(), text.as_bytes()] {
                framed.extend_from_slice(&(part.len() as u64).to_be_bytes());
                framed.extend_from_slice(part);
            }
        }
        domain_digest("trakkin:discovery-rules:v1", &framed)
    }

    fn read(file: impl Fn(&str) -> Result<Option<String>>) -> Result<Self> {
        let mut files = BTreeMap::new();
        let mut read = |name: &str| -> Result<Option<String>> {
            let text = file(name)?.map(|text| text.replace("\r\n", "\n"));
            if let Some(text) = &text {
                files.insert(name.to_owned(), text.clone());
            }
            Ok(text)
        };
        let registry: Registry =
            toml::from_str(&read(REGISTRY)?.with_context(|| format!("missing {REGISTRY}"))?)
                .with_context(|| format!("parse {REGISTRY}"))?;
        ensure!(
            registry.engine == ENGINE,
            "rules target engine {}, but this build runs engine {ENGINE}",
            registry.engine
        );
        ensure!(!registry.rules.is_empty(), "{REGISTRY} declares no rules");
        let mut names = BTreeSet::new();
        let mut rules = Vec::new();
        for entry in registry.rules {
            ensure!(
                names.insert(entry.name.clone()),
                "rule {} is declared twice",
                entry.name
            );
            if let Some([a, b]) = &entry.between {
                ensure!(a != b, "rule {} must be between two namespaces", entry.name);
            }
            if let Some(score) = &entry.score {
                score.check(&entry.name)?;
            }
            let strategy = match (entry.strategy, &entry.query) {
                (Kind::Pairs, Some(path)) => {
                    if !relative_sql(path) {
                        bail!(
                            "rule {} must name a .sql file inside the rules directory",
                            entry.name
                        );
                    }
                    let query = read(path)?
                        .with_context(|| format!("rule {} names missing {path}", entry.name))?;
                    let query = query.trim().trim_end_matches(';').trim_end().to_owned();
                    ensure!(!query.is_empty(), "rule {} has an empty query", entry.name);
                    Strategy::Pairs { query }
                }
                (Kind::Pairs, None) => bail!("rule {} needs a query", entry.name),
                (Kind::Align, None) if entry.score.is_none() => Strategy::Align,
                (Kind::Align, _) => {
                    bail!(
                        "rule {} aligns earlier claims and takes no query or score",
                        entry.name
                    )
                }
            };
            rules.push(Arc::new(Rule {
                name: entry.name,
                strategy,
                between: entry.between,
                score: entry.score,
                priority: entry.priority,
                timeout: Duration::from_secs(entry.timeout_seconds),
            }));
        }
        let examples = match read(EXAMPLES)? {
            Some(text) => {
                toml::from_str::<Examples>(&text)
                    .with_context(|| format!("parse {EXAMPLES}"))?
                    .examples
            }
            None => Vec::new(),
        };
        if let Some(example) = examples
            .iter()
            .find(|example| !names.contains(&example.rule))
        {
            bail!("an example names unknown rule {}", example.rule);
        }
        let audit = match read(AUDIT)? {
            Some(text) => toml::from_str::<audit::File>(&text)
                .with_context(|| format!("parse {AUDIT}"))?
                .resolve()?,
            None => Vec::new(),
        };
        Ok(Self {
            rebuild: false,
            as_of: chrono::Utc::now().date_naive(),
            date_match_tags: registry.date_match_tags,
            rules,
            examples,
            audit,
            files,
        })
    }
}

fn relative_sql(path: &str) -> bool {
    path.ends_with(".sql")
        && !path.contains('\\')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_registries_are_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let write =
            |name: &str, text: &str| std::fs::write(directory.path().join(name), text).unwrap();
        write("a.sql", "SELECT 1;\n");
        for (registry, message) in [
            (
                "engine = 2\n[[rules]]\nstrategy='pairs'\nname='a'\nquery='a.sql'\npriority=1\n",
                "engine",
            ),
            (
                "engine = 1\n[[rules]]\nstrategy='pairs'\nname='a'\nquery='a.sql'\npriority=1\n[rules.score.models.video]\nbias=0\nweights={x=1}\ncommit=0.9\npropose=0.5\n[rules.score.models.print]\nbias=0\nweights={y=1}\ncommit=0.9\npropose=0.5\n",
                "every model weighs the same features",
            ),
            (
                "engine = 1\n[[rules]]\nstrategy='pairs'\nname='a'\nquery='a.sql'\npriority=1\n[rules.score.models.'invalid class']\nbias=0\nweights={x=1}\ncommit=0.9\npropose=0.5\n",
                "parse rules.toml",
            ),
            ("engine = 1\nrules = []\n", "no rules"),
            (
                "engine = 1\n[[rules]]\nstrategy='pairs'\nname='a'\nquery='../a.sql'\npriority=1\n",
                "inside the rules directory",
            ),
            (
                "engine = 1\n[[rules]]\nstrategy='pairs'\nname='a'\nquery='b.sql'\npriority=1\n",
                "missing b.sql",
            ),
            (
                "engine = 1\n[[rules]]\nstrategy='pairs'\nname='a'\nquery='a.sql'\npriority=1\n[[rules]]\nstrategy='pairs'\nname='a'\nquery='a.sql'\npriority=1\n",
                "declared twice",
            ),
            (
                "engine = 1\n[[rules]]\nstrategy='pairs'\nname='a'\nquery='a.sql'\ntier='commit'\npriority=1\n",
                "parse rules.toml",
            ),
        ] {
            write(REGISTRY, registry);
            let error = format!("{:#}", RuleSet::load(directory.path()).err().unwrap());
            assert!(error.contains(message), "{registry}: {error}");
        }
        write(
            REGISTRY,
            "engine = 1\n[[rules]]\nstrategy='pairs'\nname='a'\nquery='a.sql'\npriority=1\n",
        );
        let loaded = RuleSet::load(directory.path()).unwrap();
        assert_eq!(loaded.rules[0].query(), Some("SELECT 1"));
        assert!(loaded.rules[0].timeout.is_zero());
        let digest = loaded.digest();
        write("a.sql", "SELECT 1;\r\n");
        assert_eq!(RuleSet::load(directory.path()).unwrap().digest(), digest);
        write("a.sql", "SELECT 2;\n");
        assert_ne!(RuleSet::load(directory.path()).unwrap().digest(), digest);

        std::fs::create_dir(directory.path().join("a+b")).unwrap();
        write("a+b/pair.sql", "SELECT 3");
        write(
            REGISTRY,
            "engine = 1\n[[rules]]\nstrategy='pairs'\nname='pair'\nquery='a+b/pair.sql'\nbetween=['b','a']\npriority=1\ntimeout_seconds=45\n",
        );
        let scoped = RuleSet::load(directory.path()).unwrap();
        let rule = &scoped.rules[0];
        assert_eq!(rule.timeout, Duration::from_secs(45));
        let reference = |text: &str| text.parse::<NativeRef>().unwrap();
        assert!(rule.admits(&reference("a://1"), &reference("b://1")));
        assert!(rule.admits(&reference("b://1"), &reference("a://1")));
        assert!(!rule.admits(&reference("a://1"), &reference("c://1")));
        assert_eq!(
            scoped.files.keys().collect::<Vec<_>>(),
            ["a+b/pair.sql", "rules.toml"]
        );
        write(
            REGISTRY,
            "engine = 1\n[[rules]]\nstrategy='pairs'\nname='pair'\nquery='a+b/pair.sql'\nbetween=['a','a']\npriority=1\n",
        );
        let error = format!("{:#}", RuleSet::load(directory.path()).err().unwrap());
        assert!(error.contains("between two namespaces"), "{error}");
        write(
            REGISTRY,
            "engine = 1\n[[rules]]\nstrategy='pairs'\nname='a'\nquery='a.sql'\npriority=1\n",
        );
        write(
            EXAMPLES,
            "[[examples]]\nrule='b'\nexpect='match'\npair=['a://1','b://1']\n",
        );
        let error = format!("{:#}", RuleSet::load(directory.path()).err().unwrap());
        assert!(error.contains("unknown rule b"), "{error}");
        std::fs::remove_file(directory.path().join(EXAMPLES)).unwrap();
        write(
            AUDIT,
            "[[audit]]\nrule='a'\nmapping='a://1 <=>'\nverdict='correct'\n",
        );
        let error = format!("{:#}", RuleSet::load(directory.path()).err().unwrap());
        assert!(error.contains("is invalid"), "{error}");
    }
}
