use std::collections::{HashMap, HashSet};

use crate::{
    catalog::{Catalog, Slot},
    contributions::Decisions,
    evidence::LEAD,
    lists::Lists,
};

// A single-unit entry and its unit share a node.
pub(crate) type Node = u32;

pub(crate) struct Nodes<'a> {
    pub catalog: &'a Catalog,
    pub lists: &'a Lists,
    starts: HashMap<(u32, usize), Node>,
    owners: Vec<(Node, u32, usize)>,
    count: u32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Claim {
    pub nodes: [Node; 2],
    pub pair: u32,
    pub strength: f32,
    pub accepted: bool,
    pub certain: bool,
}

#[derive(Clone)]
pub(crate) struct Clusters<'a> {
    pub nodes: &'a Nodes<'a>,
    // Each cluster forms a ring.
    next: Vec<Node>,
    pub decisions: &'a Decisions,
}

// Losing most of a pair's claims usually means a duplicate listing. Discard its remaining claims too.
pub(crate) fn settle<'a>(
    nodes: &'a Nodes<'a>,
    decisions: &'a Decisions,
    mut claims: Vec<Claim>,
) -> Clusters<'a> {
    claims.extend(decisions.same.iter().copied().map(Claim::contributed));
    claims.sort_unstable_by(|a, b| {
        b.strength
            .total_cmp(&a.strength)
            .then_with(|| a.nodes.cmp(&b.nodes))
    });
    let start = Clusters::new(nodes, decisions);
    let holds = start.clone().join_all(&claims);
    let mut shares = HashMap::<u32, (usize, usize)>::new();
    for (claim, holds) in claims.iter().zip(holds) {
        let (held, all) = shares.entry(claim.pair).or_default();
        *held += usize::from(holds);
        *all += 1;
    }
    for claim in &mut claims {
        let (held, all) = shares[&claim.pair];
        claim.accepted &= held * 2 >= all;
    }
    let mut clusters = start;
    clusters.join_all(&claims);
    clusters
}

impl Claim {
    fn contributed(nodes: [Node; 2]) -> Self {
        Self {
            nodes,
            pair: u32::MAX,
            strength: f32::INFINITY,
            accepted: true,
            certain: true,
        }
    }
}

impl<'a> Nodes<'a> {
    pub fn new(catalog: &'a Catalog, lists: &'a Lists) -> Self {
        let mut nodes = Self {
            catalog,
            lists,
            starts: HashMap::new(),
            owners: Vec::new(),
            count: catalog.entries.len() as u32,
        };
        for entry in 0..catalog.entries.len() as u32 {
            if catalog.get(entry).single() {
                continue;
            }
            for (index, list) in lists.of(entry).iter().enumerate() {
                nodes.starts.insert((entry, index), nodes.count);
                nodes.owners.push((nodes.count, entry, index));
                nodes.count += list.units.len() as u32;
            }
        }
        nodes
    }

    pub fn unit(&self, entry: u32, list: usize, unit: u32) -> Node {
        self.starts
            .get(&(entry, list))
            .map_or(entry, |start| start + unit)
    }

    pub fn entry(&self, node: Node) -> u32 {
        self.owner(node).0
    }

    pub fn owner(&self, node: Node) -> (u32, Option<(usize, u32)>) {
        if (node as usize) < self.catalog.entries.len() {
            return (node, None);
        }
        let at = self.owners.partition_point(|(start, ..)| *start <= node) - 1;
        let (start, entry, list) = self.owners[at];
        (entry, Some((list, node - start)))
    }

    pub fn slot(&self, node: Node) -> Slot {
        self.catalog.get(self.entry(node)).slot()
    }
}

impl<'a> Clusters<'a> {
    fn new(nodes: &'a Nodes<'a>, decisions: &'a Decisions) -> Self {
        Self {
            nodes,
            next: (0..nodes.count).collect(),
            decisions,
        }
    }

    pub fn of(&self, node: Node) -> impl Iterator<Item = Node> {
        let mut next = Some(node);
        std::iter::from_fn(move || {
            let found = next?;
            next = Some(self.next[found as usize]).filter(|next| *next != node);
            Some(found)
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = Vec<Node>> {
        (0..self.nodes.count)
            .filter(|&node| self.next[node as usize] != node)
            .filter(|&node| self.of(node).all(|other| node <= other))
            .map(|node| {
                let mut cluster = self.of(node).collect::<Vec<_>>();
                cluster.sort_unstable();
                cluster
            })
    }

    fn join(&mut self, one: Node, other: Node) -> bool {
        let ours = self.of(one).collect::<Vec<_>>();
        if ours.contains(&other) {
            return true;
        }
        let slots = ours
            .iter()
            .map(|node| self.nodes.slot(*node))
            .collect::<Vec<_>>();
        let apart = |a: &Node, b| self.decisions.apart(self.nodes, *a, b);
        let fits = self.of(other).all(|node| {
            !slots.contains(&self.nodes.slot(node)) && !ours.iter().any(|a| apart(a, node))
        });
        if fits {
            self.next.swap(one as usize, other as usize);
        }
        fits
    }

    fn join_all(&mut self, claims: &[Claim]) -> Vec<bool> {
        let nodes = self.nodes;
        let ends = |claim: &Claim| {
            let [one, other] = claim.nodes;
            [(one, nodes.slot(other)), (other, nodes.slot(one))]
        };
        let mut rivals = (0..)
            .zip(claims)
            .flat_map(|(index, claim)| ends(claim).map(|end| (end, index)))
            .collect::<Vec<((Node, Slot), u32)>>();
        rivals.sort_unstable();
        let mut taken = HashSet::new();
        let mut holds = Vec::with_capacity(claims.len());
        for claim in claims {
            let [one, other] = claim.nodes;
            let ambiguous = |end: &(Node, Slot)| {
                let start = rivals.partition_point(|(key, _)| key < end);
                rivals[start..]
                    .iter()
                    .take_while(|(key, _)| key == end)
                    .any(|(_, rival)| {
                        let rival = &claims[*rival as usize];
                        let [a, b] = rival.nodes;
                        let far = if a == end.0 { b } else { a };
                        rival.nodes != claim.nodes
                            && (rival.strength - claim.strength).abs() < LEAD
                            && !taken.contains(&(far, nodes.slot(end.0)))
                    })
            };
            let ends = ends(claim);
            let holding = claim.accepted
                && !ends.iter().any(|end| taken.contains(end))
                && !self.decisions.apart(nodes, one, other)
                && (claim.certain || !ends.iter().any(ambiguous))
                && self.join(one, other);
            if holding {
                taken.extend(ends);
            }
            holds.push(holding);
        }
        holds
    }
}
