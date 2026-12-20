use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use trakkin_mappings_corpus::Snapshot;
use trakkin_mappings_language::{Meaning, NativeRef, Record, evaluate, parse_record};
use trakkin_mappings_source::{
    projection::{Checker, Structure},
    storage::with_observation_batches,
};

use crate::{
    rules::Tier,
    select::{Context, Discovered, Selection},
    statement::{discovered, owned, quote, window},
    verify::check_neighborhood,
};

pub(crate) fn prove(context: &Context, selection: &mut Selection) -> Result<()> {
    let mut needed = BTreeSet::new();
    for (_, row) in context.snapshot.assertions(None, usize::MAX) {
        if !owned(&row.record) {
            needed.extend(
                row.record
                    .statement()
                    .selections()
                    .filter(|s| s.selector.is_none())
                    .map(|s| s.root.clone()),
            );
        }
    }
    if needed.is_empty() {
        return Ok(());
    }
    let mut proofs = BTreeMap::new();
    with_observation_batches(
        context.url,
        context.connections,
        selection.mappings.chunks(64),
        |reader, batch| {
            context.check()?;
            let mut checker = Checker::new(reader).pinned(&context.catalog.pins);
            let mut results = vec![];
            let mut conflicts = vec![];
            for mapping in batch
                .iter()
                .filter(|m| m.tier == Tier::Commit && m.text.contains("::"))
            {
                let record = parse_record(&mapping.text, Default::default())?;
                let relation = evaluate(&record, &mut Default::default())?;
                if !relation.exact() {
                    continue;
                }
                let mut evidence = Vec::new();
                for (link, proof) in
                    verified_links(&mut checker, context.snapshot, &needed, &record, &relation)?
                {
                    results.push(Discovered {
                        id: link.assertion_id(),
                        meaning: proof.fingerprint(),
                        text: link.format(),
                        left: proof.left[0].domain.root().clone(),
                        right: proof.right[0].domain.root().clone(),
                        rule: "address".into(),
                        tier: mapping.tier,
                        confidence: None,
                        priority: mapping.priority,
                        group: mapping.group,
                        endpoints: vec![],
                    });
                    evidence.push(proof);
                }
                if !evidence.is_empty()
                    && check_neighborhood(context.snapshot, &relation, &evidence).is_err()
                {
                    conflicts.push(mapping.id.clone());
                }
            }
            Ok((results, conflicts))
        },
        |(results, conflicts)| {
            selection.verified.address_conflicts.extend(conflicts);
            for proof in results {
                proofs.entry(proof.id.clone()).or_insert(proof);
            }
            Ok(())
        },
    )?;
    for mapping in &selection.mappings {
        proofs.remove(&mapping.id);
    }
    selection.mappings.extend(proofs.into_values());
    Ok(())
}

fn verified_links(
    checker: &mut Checker<'_, '_>,
    snapshot: &Snapshot,
    needed: &BTreeSet<NativeRef>,
    record: &Record,
    range: &Meaning,
) -> Result<Vec<(Record, Meaning)>> {
    let targets = record
        .statement()
        .selections()
        .filter_map(|s| Some((&s.root, &s.selector.as_ref()?.target)))
        .collect::<BTreeSet<_>>();
    let mut verified = Vec::new();
    for (root, target) in targets {
        let Ok(structure) = checker.structure(root, target) else {
            continue;
        };
        for (link, proof) in links(needed, &structure, range)? {
            if snapshot
                .get(&link.assertion_id())
                .is_some_and(|a| !owned(&a.record))
            {
                continue;
            }
            if checker.check(&link).iter().all(|f| f.informational()) {
                verified.push((link, proof));
            }
        }
    }
    Ok(verified)
}

fn links(
    needed: &BTreeSet<NativeRef>,
    structure: &Structure,
    range: &Meaning,
) -> Result<Vec<(Record, Meaning)>> {
    let mut links = vec![];
    for unit in &structure.units {
        let Some(reference) = unit.reference.as_ref().filter(|id| needed.contains(*id)) else {
            continue;
        };
        let Some(position) = window(&structure.root, &structure.target, &[unit], false) else {
            continue;
        };
        let text = discovered(
            &"address".parse()?,
            &[],
            &quote(reference.as_str()),
            "<=>",
            &position,
        );
        let record = parse_record(&text, Default::default())?;
        let meaning = evaluate(&record, &mut Default::default())?;
        if let [coordinate] = meaning.right.as_slice()
            && range
                .left
                .iter()
                .chain(&range.right)
                .any(|i| i.contains(coordinate))
        {
            links.push((record, meaning));
        }
    }
    Ok(links)
}

#[test]
fn publish_only_observed_members_needed_inside_the_selected_order() {
    use trakkin_mappings_source::projection::{Unit, coords};
    let text = "a://s :: episode(order=aired,episode=1..12) <=> b://s :: episode(episode=1..12)";
    let record = parse_record(text, Default::default()).unwrap();
    let range = evaluate(&record, &mut Default::default()).unwrap();
    let structure = Structure {
        root: "a://s".parse().unwrap(),
        target: "episode".parse().unwrap(),
        complete: false,
        units: [("aired", 2), ("aired", 7), ("dvd", 7), ("aired", 13)]
            .map(|(order, n)| {
                let mut unit = Unit::new(coords(&[
                    ("order", order.into()),
                    ("episode", n.to_string()),
                ]));
                unit.reference = Some(format!("a://{n}").parse().unwrap());
                unit
            })
            .into(),
    };
    let needed = ["a://7", "a://13"].map(|id| id.parse().unwrap()).into();
    let proofs = links(&needed, &structure, &range).unwrap();
    let expected = parse_record(
        "a://7 <=> a://s :: episode(order=aired,episode=7)",
        Default::default(),
    )
    .unwrap();
    assert_eq!(proofs.len(), 1);
    assert_eq!(proofs[0].0.assertion_id(), expected.assertion_id());
}
