use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::Result;
use futures_util::TryStreamExt;
use serde::Serialize;
use sqlx::{PgConnection, Row};
use trakkin_mappings_corpus::{DISCOVERED, Snapshot};
use trakkin_mappings_language::{
    Alignment, Argument, Domain, Identifier, Meaning, NativeRef, Polarity, Record, Relation,
};
use trakkin_mappings_source::projection::DimensionRole;

const AUTHORED: &str = "authored";

const MAX_COMPOSITION: usize = 4;

#[derive(Debug, Default, Serialize)]
pub struct Reach {
    pub total: u64,
    pub direct: u64,
    pub composed: u64,
}

#[derive(Debug, Default, Serialize)]
pub struct Lost {
    pub works_direct: u64,
    pub works_composed: u64,
    pub units_direct: u64,
    pub units_composed: u64,
}

#[derive(Debug, Default, Serialize)]
pub struct Score {
    pub present: usize,
    pub correct: usize,
    pub incorrect: usize,
    pub uncertain: usize,
    pub missing: usize,
    pub reachable: usize,
    pub precision: Option<f64>,
    pub lower: Option<f64>,
}

#[derive(Debug, Default, Serialize)]
pub struct IdentifierRecovery {
    pub identifiers: usize,
    pub recovered: usize,
}

#[derive(Debug, Serialize)]
pub struct Evaluation {
    pub revision: String,
    pub mappings: BTreeMap<String, usize>,
    pub whole_only: BTreeMap<String, usize>,
    pub works: BTreeMap<String, Reach>,
    pub units: BTreeMap<String, Reach>,
    pub marginal: BTreeMap<String, Lost>,
    pub audit: BTreeMap<String, Score>,
    pub identifier_recovery: BTreeMap<String, IdentifierRecovery>,
}

struct Work {
    namespace: u16,
    class: u8,
    units: Vec<(u32, u64)>,
}

type Rational = num_rational::Rational64;

#[derive(Clone, Copy)]
struct Fragment {
    from: u32,
    lo: Rational,
    hi: Option<Rational>,
    to: u32,
    start: Rational,
    slope: Rational,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Span {
    lo: Rational,
    hi: Option<Rational>,
}

struct Reached {
    domain: u32,
    span: Span,
    scale: Rational,
    shift: Rational,
}

struct Edge {
    rule: u16,
    roots: Vec<u32>,
    units: bool,
    fragments: Vec<Fragment>,
}

type Graph = HashMap<u32, Vec<Fragment>>;

#[derive(Clone, Copy)]
struct Place {
    item: u32,
    target: Option<u32>,
    view: u32,
}

struct Interner<T: std::hash::Hash + Eq + Clone> {
    ids: HashMap<T, u32>,
    values: Vec<T>,
}

struct Corpus {
    namespaces: Vec<String>,
    works: HashMap<u32, Work>,
    domains: Interner<Domain>,
    places: Vec<Place>,
    rules: Vec<String>,
    edges: Vec<Edge>,
}

#[derive(Default)]
struct Builder {
    items: Interner<NativeRef>,
    targets: Interner<Identifier>,
    rules: Interner<String>,
    domains: Interner<Domain>,
    edges: Vec<Edge>,
}

impl Fragment {
    fn new(fragment: &trakkin_mappings_language::Fragment, from: u32, to: u32) -> Option<Self> {
        let exact = |value: &num_rational::BigRational| {
            Some(Rational::new(
                num_traits::ToPrimitive::to_i64(value.numer())?,
                num_traits::ToPrimitive::to_i64(value.denom())?,
            ))
        };
        let upper = |upper: &Option<num_rational::BigRational>| match upper {
            Some(upper) => exact(upper).map(Some),
            None => Some(None),
        };
        Some(Self {
            from,
            lo: exact(&fragment.origin.lower)?,
            hi: upper(&fragment.origin.upper)?,
            to,
            start: exact(&fragment.target.lower)?,
            slope: exact(&fragment.slope)?,
        })
    }

    fn shift(&self) -> Rational {
        self.start - self.lo * self.slope
    }
}

impl Span {
    fn meet(self, other: Span) -> Option<Span> {
        let lo = self.lo.max(other.lo);
        let hi = match (self.hi, other.hi) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (bound, None) | (None, bound) => bound,
        };
        hi.is_none_or(|hi| lo < hi).then_some(Span { lo, hi })
    }
}

fn union(mut spans: Vec<Span>) -> Vec<Span> {
    spans.sort_by_key(|span| span.lo);
    let mut merged: Vec<Span> = Vec::new();
    for span in spans {
        match merged.last_mut() {
            Some(last) if last.hi.is_none_or(|hi| span.lo <= hi) => {
                last.hi = match (last.hi, span.hi) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    _ => None,
                };
            }
            _ => merged.push(span),
        }
    }
    merged
}

fn length(spans: &[Span]) -> Option<Rational> {
    spans
        .iter()
        .map(|span| span.hi.map(|hi| hi - span.lo))
        .sum()
}

fn covers(spans: &[Span], whole: Span) -> bool {
    union(spans.to_vec()).iter().any(|span| {
        span.lo <= whole.lo
            && match (span.hi, whole.hi) {
                (None, _) => true,
                (Some(_), None) => false,
                (Some(end), Some(hi)) => hi <= end,
            }
    })
}

fn graph<'e>(edges: impl Iterator<Item = &'e Edge>) -> Graph {
    let mut outgoing = Graph::new();
    for edge in edges {
        for fragment in &edge.fragments {
            outgoing.entry(fragment.from).or_default().push(*fragment);
        }
    }
    outgoing
}

fn walk(outgoing: &Graph, from: u32, within: Span, mut visit: impl FnMut(&Reached, usize)) {
    let mut frontier = outgoing
        .get(&from)
        .into_iter()
        .flatten()
        .filter_map(|fragment| {
            Some(Reached {
                domain: fragment.to,
                span: within.meet(Span {
                    lo: fragment.lo,
                    hi: fragment.hi,
                })?,
                scale: fragment.slope,
                shift: fragment.shift(),
            })
        })
        .collect::<Vec<_>>();
    for depth in 0..MAX_COMPOSITION {
        let mut next = Vec::new();
        for reached in &frontier {
            visit(reached, depth);
            if depth + 1 == MAX_COMPOSITION {
                continue;
            }
            let image = |value: Rational| value * reached.scale + reached.shift;
            let back = |value: Rational| (value - reached.shift) / reached.scale;
            for fragment in outgoing.get(&reached.domain).into_iter().flatten() {
                if fragment.to == from {
                    continue;
                }
                let Some(met) = (Span {
                    lo: image(reached.span.lo),
                    hi: reached.span.hi.map(image),
                })
                .meet(Span {
                    lo: fragment.lo,
                    hi: fragment.hi,
                }) else {
                    continue;
                };
                next.push(Reached {
                    domain: fragment.to,
                    span: Span {
                        lo: back(met.lo),
                        hi: met.hi.map(back),
                    },
                    scale: reached.scale * fragment.slope,
                    shift: fragment.start + (reached.shift - fragment.lo) * fragment.slope,
                });
            }
        }
        frontier = next;
    }
}

fn implied(outgoing: &Graph, fragment: &Fragment) -> bool {
    let whole = Span {
        lo: fragment.lo,
        hi: fragment.hi,
    };
    let mut found = Vec::new();
    walk(outgoing, fragment.from, whole, |reached, _| {
        if reached.domain == fragment.to
            && reached.scale == fragment.slope
            && reached.shift == fragment.shift()
        {
            found.push(reached.span);
        }
    });
    covers(&found, whole)
}

impl<T: std::hash::Hash + Eq + Clone> Default for Interner<T> {
    fn default() -> Self {
        Self {
            ids: HashMap::new(),
            values: Vec::new(),
        }
    }
}

impl<T: std::hash::Hash + Eq + Clone> Interner<T> {
    fn id(&mut self, value: &T) -> u32 {
        if let Some(id) = self.ids.get(value) {
            return *id;
        }
        let id = self.values.len() as u32;
        self.ids.insert(value.clone(), id);
        self.values.push(value.clone());
        id
    }
}

impl Corpus {
    fn fragments(&self, meaning: &Meaning) -> Option<Vec<Fragment>> {
        let Alignment::Positional(found) = &meaning.alignment else {
            return None;
        };
        let reversible = meaning.operator.relation == Relation::Eq;
        let mut fragments = Vec::new();
        for fragment in found {
            let directions = [
                Some(fragment.clone()),
                reversible.then(|| fragment.reversed()),
            ];
            for fragment in directions.into_iter().flatten() {
                fragments.push(Fragment::new(
                    &fragment,
                    *self.domains.ids.get(&fragment.origin.domain)?,
                    *self.domains.ids.get(&fragment.target.domain)?,
                )?);
            }
        }
        Some(fragments)
    }
}

pub async fn evaluate(
    conn: &mut PgConnection,
    snapshot: &Snapshot,
    audit: &[crate::rules::audit::Audited],
) -> Result<Evaluation> {
    let corpus = load(conn, snapshot).await?;
    let all = vec![true; corpus.rules.len()];
    let (works, units) = coverage(&corpus, &all);
    let mut marginal = BTreeMap::new();
    for (index, rule) in corpus.rules.iter().enumerate() {
        let mut included = all.clone();
        included[index] = false;
        let (without_works, without_units) = coverage(&corpus, &included);
        let lost = |full: &BTreeMap<String, Reach>, less: &BTreeMap<String, Reach>| {
            full.iter()
                .fold((0, 0), |(direct, composed), (key, reach)| {
                    let other = less.get(key);
                    (
                        direct + reach.direct - other.map_or(0, |other| other.direct),
                        composed + reach.composed - other.map_or(0, |other| other.composed),
                    )
                })
        };
        let (works_direct, works_composed) = lost(&works, &without_works);
        let (units_direct, units_composed) = lost(&units, &without_units);
        marginal.insert(
            rule.clone(),
            Lost {
                works_direct,
                works_composed,
                units_direct,
                units_composed,
            },
        );
    }
    let mut mappings = BTreeMap::<String, usize>::new();
    let mut whole_only = BTreeMap::<String, usize>::new();
    for edge in &corpus.edges {
        let rule = &corpus.rules[edge.rule as usize];
        *mappings.entry(rule.clone()).or_default() += 1;
        if !edge.units {
            *whole_only
                .entry(format!("{rule} {}", pair_label(&corpus, &edge.roots)))
                .or_default() += 1;
        }
    }
    let outgoing = graph(corpus.edges.iter());
    Ok(Evaluation {
        revision: snapshot.commit().to_string(),
        mappings,
        whole_only,
        works,
        units,
        marginal,
        audit: score(snapshot, audit, &corpus, &outgoing),
        identifier_recovery: identifier_recovery(&corpus),
    })
}

fn pair_label(corpus: &Corpus, roots: &[u32]) -> String {
    let names = roots
        .iter()
        .filter_map(|root| corpus.works.get(root))
        .map(|work| corpus.namespaces[work.namespace as usize].as_str())
        .collect::<BTreeSet<_>>();
    names.into_iter().collect::<Vec<_>>().join(" \u{2194} ")
}

fn producer(record: &Record) -> String {
    match record
        .metadata()
        .annotation(DISCOVERED)
        .and_then(|annotation| annotation.arguments.first())
    {
        Some(Argument::Identifier(rule)) => rule.to_string(),
        _ => AUTHORED.to_owned(),
    }
}

async fn load(conn: &mut PgConnection, snapshot: &Snapshot) -> Result<Corpus> {
    let namespaces = snapshot
        .manifest()
        .namespaces
        .keys()
        .map(|namespace| namespace.to_string())
        .filter(|namespace| trakkin_mappings_source::registry::definition(namespace).is_some())
        .collect::<Vec<_>>();
    let mut items = Interner::<NativeRef>::default();
    let mut classes = Interner::<String>::default();
    let mut targets = Interner::<Identifier>::default();
    let mut kinds = HashMap::<u32, String>::new();
    let mut works = HashMap::new();
    let mut rows = sqlx::query(
        "SELECT
             item.reference, item.source, item.media_class, item.kind,
             array_remove(array_agg(target.target ORDER BY target.target), null)
                 AS targets,
             array_remove(
                 array_agg(coalesce(target.count, 0) ORDER BY target.target), null
             )
                 AS counts
         FROM ingestion.item
         LEFT JOIN ingestion.item_target AS target
             ON
                 item.source = target.source AND item.key = target.key
                 AND target.comparable
         WHERE
             item.source = any($1)
             AND (cardinality($2::text[]) = 0 OR item.media_class = any($2))
         GROUP BY item.reference, item.source, item.media_class, item.kind",
    )
    .bind(&namespaces)
    .bind(crate::run::classes(snapshot))
    .fetch(&mut *conn);
    while let Some(row) = rows.try_next().await? {
        let reference: NativeRef = row.try_get::<&str, _>("reference")?.parse()?;
        let source: &str = row.try_get("source")?;
        let namespace = namespaces.iter().position(|n| n == source).unwrap_or(0) as u16;
        let class = classes.id(&row.try_get::<String, _>("media_class")?) as u8;
        let names: Vec<String> = row.try_get("targets")?;
        let counts: Vec<i64> = row.try_get("counts")?;
        let units = names
            .iter()
            .zip(counts)
            .map(|(name, count)| Ok((targets.id(&name.parse()?), count as u64)))
            .collect::<Result<Vec<_>>>()?;
        let id = items.id(&reference);
        kinds.insert(id, row.try_get("kind")?);
        works.insert(
            id,
            Work {
                namespace,
                class,
                units,
            },
        );
    }
    drop(rows);
    let mut builder = Builder {
        items,
        targets,
        ..Builder::default()
    };
    for (_, assertion) in snapshot.assertions(None, usize::MAX) {
        let roots = assertion
            .record
            .statement()
            .selections()
            .map(|selection| selection.root.clone())
            .collect::<Vec<_>>();
        builder.add(&producer(&assertion.record), &roots, &assertion.evaluated());
    }
    Ok(builder.finish(namespaces, works, &kinds))
}

impl Builder {
    fn add(&mut self, rule: &str, roots: &[NativeRef], meaning: &Meaning) {
        if meaning.operator.polarity != Polarity::Assert {
            return;
        }
        let roots = roots
            .iter()
            .map(|root| self.items.id(root))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut units = false;
        let mut fragments = Vec::new();
        if let Alignment::Positional(found) = &meaning.alignment {
            let reversible = meaning.operator.relation == Relation::Eq;
            for fragment in found {
                if matches!(fragment.origin.domain, Domain::Point { .. })
                    || matches!(fragment.target.domain, Domain::Point { .. })
                {
                    continue;
                }
                units |= matches!(fragment.origin.domain, Domain::Axis { .. })
                    || matches!(fragment.target.domain, Domain::Axis { .. });
                let directions = [
                    Some(fragment.clone()),
                    reversible.then(|| fragment.reversed()),
                ];
                for fragment in directions.into_iter().flatten() {
                    let from = self.domains.id(&fragment.origin.domain);
                    let to = self.domains.id(&fragment.target.domain);
                    fragments.extend(Fragment::new(&fragment, from, to));
                }
            }
        }
        self.edges.push(Edge {
            rule: self.rules.id(&rule.to_owned()) as u16,
            roots,
            units,
            fragments,
        });
    }

    fn finish(
        mut self,
        namespaces: Vec<String>,
        works: HashMap<u32, Work>,
        kinds: &HashMap<u32, String>,
    ) -> Corpus {
        let mut views = Interner::<Vec<(String, String)>>::default();
        let places = self
            .domains
            .values
            .iter()
            .map(|domain| match domain {
                Domain::Axis {
                    root, target, at, ..
                } => {
                    let item = self.items.id(root);
                    let descriptor = kinds.get(&item).and_then(|kind| {
                        trakkin_mappings_source::projection::target_descriptor(
                            root,
                            kind,
                            target.as_str(),
                        )
                    });
                    let view = at
                        .iter()
                        .filter(|(name, _)| {
                            descriptor.is_some_and(|descriptor| {
                                descriptor.dimensions.iter().any(|(dimension, role)| {
                                    *dimension == name.as_str() && *role == DimensionRole::View
                                })
                            })
                        })
                        .map(|(name, value)| (name.to_string(), value.clone()))
                        .collect();
                    Place {
                        item,
                        target: Some(self.targets.id(target)),
                        view: views.id(&view),
                    }
                }
                Domain::Id(root) => Place {
                    item: self.items.id(root),
                    target: None,
                    view: 0,
                },
                Domain::Point { .. } => unreachable!("point domains are not interned"),
            })
            .collect();
        Corpus {
            namespaces,
            works,
            domains: self.domains,
            places,
            rules: self.rules.values,
            edges: self.edges,
        }
    }
}

fn coverage(
    corpus: &Corpus,
    included: &[bool],
) -> (BTreeMap<String, Reach>, BTreeMap<String, Reach>) {
    let count = corpus.namespaces.len();
    let outgoing = graph(
        corpus
            .edges
            .iter()
            .filter(|edge| included[edge.rule as usize]),
    );
    let namespace = |domain: u32| {
        corpus
            .works
            .get(&corpus.places[domain as usize].item)
            .map(|work| work.namespace)
    };
    let mut spans = HashMap::<(u32, u16), (Vec<Span>, Vec<Span>)>::new();
    for &from in outgoing.keys() {
        let Some(own) = namespace(from) else {
            continue;
        };
        let everything = Span {
            lo: Rational::from_integer(i64::MIN / 4),
            hi: None,
        };
        walk(&outgoing, from, everything, |reached, depth| {
            if let Some(other) = namespace(reached.domain)
                && other != own
            {
                let (direct, composed) = spans.entry((from, other)).or_default();
                if depth == 0 {
                    direct.push(reached.span);
                }
                composed.push(reached.span);
            }
        });
    }
    let mut reach = HashMap::<(u32, u16), (bool, bool)>::new();
    let mut covered = HashMap::<(u32, u32, u16, u32), [Option<Rational>; 2]>::new();
    let add = |total: &mut Option<Rational>, spans: Vec<Span>| {
        *total = total.zip(length(&union(spans))).map(|(a, b)| a + b);
    };
    for ((domain, other), (direct, composed)) in spans {
        let place = corpus.places[domain as usize];
        let linked = reach.entry((place.item, other)).or_default();
        linked.0 |= !direct.is_empty();
        linked.1 = true;
        let Some(target) = place.target else {
            continue;
        };
        let entry = covered
            .entry((place.item, target, other, place.view))
            .or_insert([Some(Rational::default()); 2]);
        add(&mut entry[0], direct);
        add(&mut entry[1], composed);
    }
    let mut best = HashMap::<(u32, u32, u16), [Option<Rational>; 2]>::new();
    for ((item, target, other, _), lengths) in covered {
        let entry = best
            .entry((item, target, other))
            .or_insert([Some(Rational::default()); 2]);
        for (best, length) in entry.iter_mut().zip(lengths) {
            *best = best.zip(length).map(|(a, b)| a.max(b));
        }
    }
    let mut classes = vec![0u64; count];
    let mut kinds = vec![BTreeSet::<(u8, u32)>::new(); count];
    for work in corpus.works.values() {
        classes[work.namespace as usize] |= 1 << work.class;
        for (target, _) in &work.units {
            kinds[work.namespace as usize].insert((work.class, *target));
        }
    }
    let mut works = BTreeMap::new();
    let mut units = BTreeMap::new();
    for (index, work) in &corpus.works {
        for other in 0..count as u16 {
            if other == work.namespace || classes[other as usize] & (1 << work.class) == 0 {
                continue;
            }
            let label = format!(
                "{} \u{2192} {}",
                corpus.namespaces[work.namespace as usize], corpus.namespaces[other as usize]
            );
            let entry: &mut Reach = works.entry(label.clone()).or_default();
            entry.total += 1;
            let (direct, composed) = reach.get(&(*index, other)).copied().unwrap_or_default();
            entry.direct += u64::from(direct);
            entry.composed += u64::from(composed);
            for &(target, total) in &work.units {
                if total == 0 || !kinds[other as usize].contains(&(work.class, target)) {
                    continue;
                }
                let entry: &mut Reach = units.entry(label.clone()).or_default();
                entry.total += total;
                let [direct, composed] = best
                    .get(&(*index, target, other))
                    .copied()
                    .unwrap_or([Some(Rational::default()); 2]);
                let counted = |value: Option<Rational>| {
                    value.map_or(total, |value| {
                        u64::try_from(value.floor().to_integer())
                            .unwrap_or_default()
                            .min(total)
                    })
                };
                entry.direct += counted(direct);
                entry.composed += counted(composed);
            }
        }
    }
    (works, units)
}

fn score(
    snapshot: &Snapshot,
    audit: &[crate::rules::audit::Audited],
    corpus: &Corpus,
    outgoing: &Graph,
) -> BTreeMap<String, Score> {
    use crate::rules::audit::Judgement;
    let produced = |entry: &crate::rules::audit::Audited| {
        snapshot
            .by_reference(&entry.pair[0], None, usize::MAX)
            .find(|(_, assertion)| assertion.evaluated() == entry.meaning)
            .map(|(_, assertion)| producer(&assertion.record))
    };
    let reachable = |meaning: &Meaning| {
        corpus.fragments(meaning).is_some_and(|fragments| {
            !fragments.is_empty() && fragments.iter().all(|fragment| implied(outgoing, fragment))
        })
    };
    let mut scores = BTreeMap::<String, Score>::new();
    for entry in audit {
        match produced(entry) {
            Some(rule) => {
                for key in [format!("curated {rule}"), "curated".to_owned()] {
                    let score = scores.entry(key).or_default();
                    score.present += 1;
                    match entry.verdict {
                        Judgement::Correct => score.correct += 1,
                        Judgement::Incorrect => score.incorrect += 1,
                        Judgement::Uncertain => score.uncertain += 1,
                    }
                }
            }
            None => {
                let score = scores.entry("curated".to_owned()).or_default();
                score.missing += 1;
                score.reachable +=
                    usize::from(entry.verdict == Judgement::Correct && reachable(&entry.meaning));
            }
        }
    }
    for score in scores.values_mut() {
        let judged = (score.correct + score.incorrect) as f64;
        if judged > 0.0 {
            let p = score.correct as f64 / judged;
            let z = 1.96f64;
            let centre = p + z * z / (2.0 * judged);
            let margin = z * (p * (1.0 - p) / judged + z * z / (4.0 * judged * judged)).sqrt();
            score.precision = Some(p);
            score.lower = Some((centre - margin) / (1.0 + z * z / judged));
        }
    }
    scores
}

fn identifier_recovery(corpus: &Corpus) -> BTreeMap<String, IdentifierRecovery> {
    let Some(identifier) = corpus.rules.iter().position(|rule| rule == "identifier") else {
        return BTreeMap::new();
    };
    let outgoing = graph(
        corpus
            .edges
            .iter()
            .filter(|edge| edge.rule as usize != identifier),
    );
    let mut identifier_recovery = BTreeMap::<String, IdentifierRecovery>::new();
    for edge in corpus
        .edges
        .iter()
        .filter(|edge| edge.rule as usize == identifier && edge.roots.len() == 2)
    {
        let entry = identifier_recovery
            .entry(pair_label(corpus, &edge.roots))
            .or_default();
        entry.identifiers += 1;
        entry.recovered += usize::from(
            !edge.fragments.is_empty()
                && edge
                    .fragments
                    .iter()
                    .all(|fragment| implied(&outgoing, fragment)),
        );
    }
    identifier_recovery
}

#[cfg(test)]
mod tests {
    use trakkin_mappings_language::{EvaluationBudget, evaluate, parse_record};

    use super::*;

    fn meaning(text: &str) -> Meaning {
        let record = parse_record(text, Default::default()).unwrap();
        evaluate(&record, &mut EvaluationBudget::default()).unwrap()
    }

    fn corpus(works: &[(&str, u16, u64)], statements: &[&str]) -> Corpus {
        let mut builder = Builder::default();
        let episode = builder.targets.id(&"episode".parse().unwrap());
        let works = works
            .iter()
            .map(|(root, namespace, count)| {
                (
                    builder.items.id(&root.parse().unwrap()),
                    Work {
                        namespace: *namespace,
                        class: 0,
                        units: vec![(episode, *count)],
                    },
                )
            })
            .collect();
        for text in statements {
            let record = parse_record(text, Default::default()).unwrap();
            let roots = record
                .statement()
                .selections()
                .map(|selection| selection.root.clone())
                .collect::<Vec<_>>();
            builder.add("rule", &roots, &meaning(text));
        }
        builder.finish(
            vec!["a".into(), "b".into(), "c".into()],
            works,
            &HashMap::new(),
        )
    }

    fn reach(corpus: &Corpus) -> BTreeMap<String, [u64; 4]> {
        let (works, units) = coverage(corpus, &vec![true; corpus.rules.len()]);
        works
            .into_iter()
            .map(|(label, works)| {
                let units = units.get(&label);
                (
                    label,
                    [
                        works.direct,
                        works.composed,
                        units.map_or(0, |units| units.direct),
                        units.map_or(0, |units| units.composed),
                    ],
                )
            })
            .collect()
    }

    #[test]
    fn content_reached_directly_and_through_another_source_counts_once() {
        let corpus = corpus(
            &[
                ("a://show/1", 0, 10),
                ("b://show/1", 1, 10),
                ("c://show/1", 2, 10),
            ],
            &[
                "a://show/1 :: episode(episode=1..2) <=> b://show/1 :: episode(episode=1..2)",
                "a://show/1 :: episode(episode=1..2) <=> c://show/1 :: episode(episode=1..2)",
                "c://show/1 :: episode(episode=1..2) <=> b://show/1 :: episode(episode=1..2)",
            ],
        );
        assert_eq!(reach(&corpus)["a \u{2192} b"], [1, 1, 2, 2]);
    }

    #[test]
    fn containment_reaches_only_forward_and_composition_reaches_further() {
        let corpus = corpus(
            &[
                ("a://show/1", 0, 4),
                ("b://show/1", 1, 8),
                ("c://show/1", 2, 8),
            ],
            &[
                "a://show/1 => b://show/1",
                "b://show/1 :: episode(episode=1..8) <=> c://show/1 :: episode(episode=1..8)",
            ],
        );
        let reach = reach(&corpus);
        assert_eq!(reach["a \u{2192} b"], [1, 1, 0, 0]);
        assert_eq!(reach["b \u{2192} a"], [0, 0, 0, 0]);
        assert_eq!(reach["c \u{2192} b"], [1, 1, 8, 8]);
        assert_eq!(reach["a \u{2192} c"], [0, 0, 0, 0]);
    }

    #[test]
    fn weighted_units_are_measured_in_each_source_own_units() {
        let corpus = corpus(
            &[("a://show/1", 0, 2), ("b://show/1", 1, 4)],
            &["a://show/1 :: episode(episode=1..2) @2 <=> b://show/1 :: episode(episode=1..4)"],
        );
        let reach = reach(&corpus);
        assert_eq!(reach["a \u{2192} b"], [1, 1, 2, 2]);
        assert_eq!(reach["b \u{2192} a"], [1, 1, 4, 4]);
    }

    #[test]
    fn a_mapping_is_reachable_only_when_composition_implies_the_same_positions() {
        let corpus = corpus(
            &[
                ("a://show/1", 0, 4),
                ("b://show/1", 1, 8),
                ("c://show/1", 2, 4),
            ],
            &[
                "a://show/1 :: episode(episode=1..4) <=> c://show/1 :: episode(episode=1..4)",
                "c://show/1 :: episode(episode=1..4) <=> b://show/1 :: episode(episode=5..8)",
                "a://show/1 <=> b://show/1",
            ],
        );
        let outgoing = graph(corpus.edges.iter());
        let implied = |text: &str| {
            corpus.fragments(&meaning(text)).is_some_and(|fragments| {
                fragments
                    .iter()
                    .all(|fragment| super::implied(&outgoing, fragment))
            })
        };
        assert!(implied(
            "a://show/1 :: episode(episode=2..3) <=> b://show/1 :: episode(episode=6..7)"
        ));
        assert!(!implied(
            "a://show/1 :: episode(episode=1..4) <=> b://show/1 :: episode(episode=1..4)"
        ));
        assert!(!implied(
            "a://show/1 :: episode(episode=1..5) <=> b://show/1 :: episode(episode=5..9)"
        ));
    }
}
