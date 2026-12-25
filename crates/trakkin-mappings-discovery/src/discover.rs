use std::{
    collections::{BTreeMap, HashMap, HashSet},
    num::NonZeroUsize,
    thread,
};

use anyhow::Result;
use trakkin_mappings_corpus::Snapshot;
use trakkin_mappings_language::{Digest, Record, parse_record};

use crate::{
    Progress, Size,
    anchors::Anchors,
    candidates::{Candidate, candidates, merge},
    catalog::{Catalog, Slot},
    compare::{Comparison, claims, compare, in_parallel},
    contributions::Contributions,
    lists::Lists,
    mappings::{Mappings, mappings, write},
    nodes::{Clusters, Nodes, settle},
    run::Step,
    statement::discovered,
};

/// Everything that one run found.
pub(crate) struct Discovery {
    /// Certain enough to publish without anyone looking.
    pub mappings: Vec<Found>,
    /// Likely, but for people to decide.
    pub suggestions: Vec<Found>,
    /// Contributions to write anew, by the ID they have now.
    pub followed: BTreeMap<Digest, Record>,
    /// How much each source lists.
    pub sources: BTreeMap<String, Size>,
}

/// A statement about two entries.
pub(crate) struct Found {
    pub id: Digest,
    pub text: String,
    pub entries: [u32; 2],
    /// How sure it is that the two belong together, in percent. Unknown when they were only found
    /// through other entries.
    pub confidence: Option<u8>,
}

struct Author<'a> {
    catalog: &'a Catalog,
    clusters: &'a Clusters<'a>,
    contributions: &'a Contributions,
    published: &'a [bool],
    comparisons: HashMap<[u32; 2], &'a Comparison>,
}

/// Works out every mapping from the source data and what people contributed.
pub(crate) fn discover(
    url: &str,
    connections: NonZeroUsize,
    catalog: &Catalog,
    snapshot: &Snapshot,
    step: &Step,
) -> Result<Discovery> {
    let threads = thread::available_parallelism().unwrap_or(NonZeroUsize::MIN);
    let anchors = Anchors::load(url, connections, catalog, snapshot)?;
    let contributions = Contributions::new(snapshot, &anchors);
    let mut found = candidates(catalog);
    found.extend(contributions.candidates(catalog));
    let found = merge(found);
    let lists = Lists::load(url, connections, catalog, &wanted(catalog, &found), step)?;
    step(Progress::Comparing(found.len()))?;
    let comparisons = compare(catalog, &lists, found, threads);
    let nodes = Nodes::new(catalog, &lists);
    let decisions = contributions.decisions(&nodes);
    let clusters = settle(&nodes, &decisions, claims(&nodes, &comparisons));
    let namespaces = &snapshot.manifest().namespaces;
    let known = |source: &&str| namespaces.keys().any(|name| name.as_str() == *source);
    let published = catalog.sources.iter().map(known).collect::<Vec<_>>();
    let author = Author {
        catalog,
        clusters: &clusters,
        contributions: &contributions,
        published: &published,
        comparisons: comparisons
            .iter()
            .map(|found| (found.entries(), found))
            .collect(),
    };
    let mapped = mappings(&clusters, &published);
    let taken = mapped
        .iter()
        .flat_map(|mapped| [mapped.entries, [mapped.entries[1], mapped.entries[0]]])
        .map(|[one, other]| (one, catalog.get(other).slot()))
        .collect::<HashSet<_>>();
    let open = comparisons
        .iter()
        .filter(|found| author.open(found, &taken))
        .collect::<Vec<_>>();
    step(Progress::Writing(mapped.len()))?;
    let mappings = in_parallel(threads, &mapped, |mapped| author.mappings(mapped));
    let suggestions = in_parallel(threads, &open, |found| author.suggestions(found));
    Ok(Discovery {
        mappings: mappings.into_iter().flatten().collect(),
        suggestions: suggestions.into_iter().flatten().collect(),
        followed: contributions.followed,
        sources: sizes(catalog, &lists, &mapped),
    })
}

/// Only entries that have something to be compared with need their lists.
fn wanted(catalog: &Catalog, found: &[Candidate]) -> Vec<u32> {
    let compared = found.iter().flat_map(|pair| [pair.left, pair.right]);
    let entries = (0..).zip(&catalog.entries);
    let related = entries.filter(|(_, entry)| !entry.relations.is_empty());
    let mut wanted = compared
        .chain(related.map(|(index, _)| index))
        .filter(|index| !catalog.get(*index).targets.is_empty())
        .collect::<Vec<_>>();
    wanted.sort_unstable();
    wanted.dedup();
    wanted
}

fn sizes(catalog: &Catalog, lists: &Lists, mapped: &[Mappings]) -> BTreeMap<String, Size> {
    let mapped = mapped.iter().flat_map(|mapped| mapped.entries);
    let mapped = mapped.collect::<HashSet<_>>();
    let mut sizes = BTreeMap::<String, Size>::new();
    for (index, entry) in (0..).zip(&catalog.entries) {
        let source = catalog.sources[usize::from(entry.source)];
        let size = sizes.entry(source.to_owned()).or_default();
        let units = lists.of(index).iter().map(|list| list.units.len());
        size.revision = catalog.revisions[source];
        size.entries += 1;
        size.mapped += usize::from(mapped.contains(&index));
        size.units += units.sum::<usize>();
    }
    sizes
}

impl Author<'_> {
    fn mappings(&self, mapped: &Mappings) -> Vec<Found> {
        let [one, other] = mapped.entries;
        let compared = [[one, other], [other, one]]
            .iter()
            .find_map(|pair| self.comparisons.get(pair).copied())
            .filter(|found| found.accepted(self.catalog));
        let through = mapped.others.iter().filter(|_| compared.is_none());
        let through = through
            .map(|source| self.catalog.sources[usize::from(*source)])
            .collect::<Vec<_>>();
        let statements = mapped.statements.iter();
        statements
            .filter_map(|statement| self.found(mapped.entries, compared, &through, statement))
            .collect()
    }

    /// Whether people can decide about a comparison, because its entries have nothing else yet.
    fn open(&self, found: &Comparison, taken: &HashSet<(u32, Slot)>) -> bool {
        let [left, right] = found.entries().map(|entry| self.catalog.get(entry));
        let part = left.container() != right.container();
        let public = [left, right]
            .iter()
            .all(|entry| self.published[usize::from(entry.source)]);
        public
            && !taken.contains(&(found.left, right.slot()))
            && (part || !taken.contains(&(found.right, left.slot())))
    }

    /// Units follow by themselves once people say that two entries are the same.
    fn suggestions(&self, found: &Comparison) -> Vec<Found> {
        let entries = found.entries();
        let mut same = found.same(self.clusters.nodes);
        if same.first() == Some(&entries) {
            same.truncate(1);
        }
        let statements = write(self.clusters, entries, same.into_iter(), 1);
        let statements = statements.iter();
        statements
            .filter_map(|statement| self.found(entries, Some(found), &[], statement))
            .collect()
    }

    fn found(
        &self,
        entries: [u32; 2],
        compared: Option<&Comparison>,
        through: &[&str],
        statement: &str,
    ) -> Option<Found> {
        let evidence = compared.map(|found| found.evidence);
        let kinds = evidence.iter().flat_map(|evidence| evidence.kinds());
        let text = discovered(kinds, through.iter().copied(), statement);
        let record = parse_record(&text, Default::default()).expect("a valid statement");
        self.contributions.allow(&record).then(|| Found {
            id: record.assertion_id(),
            text: record.format(),
            entries,
            confidence: evidence.map(|evidence| evidence.confidence()),
        })
    }
}
