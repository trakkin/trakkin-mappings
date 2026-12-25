use std::{
    collections::{BTreeSet, HashMap},
    num::NonZeroUsize,
};

use anyhow::Result;
use trakkin_mappings_corpus::Snapshot;
use trakkin_mappings_language::{
    Annotation, Argument, Composition, Coordinates, Digest, Expression, Identifier, NativeRef,
    Record, Selection, Value, evaluate, parse_record, replace_statement,
};
use trakkin_mappings_source::{
    projection::{DimensionRole, Structure, selector, structure},
    storage::with_observation_batches,
};

use crate::{
    catalog::{Catalog, fingerprint},
    statement::{numbers, owned, quote, selection},
};

/// The annotation that says which units a contribution is about.
const ANCHORED: &str = "anchored";
const SIDES: [&str; 2] = ["left", "right"];

/// Stands for a unit without an ID.
const UNKNOWN: &str = "unknown";

/// Longer ranges are about the numbers rather than about single units.
const LONGEST: usize = 10_000;
const BATCH: usize = 8;

/// Where the sources keep the units that people wrote about. A source can number a unit anew, but
/// its ID stays the same.
#[derive(Default)]
pub(crate) struct Anchors {
    ids: HashMap<Address, NativeRef>,
    places: HashMap<(NativeRef, Option<String>), Address>,
}

/// An entry as a whole or one of its units.
#[derive(Clone, Eq, Hash, PartialEq)]
struct Address {
    root: NativeRef,
    place: Option<Place>,
}

#[derive(Clone, Eq, Hash, PartialEq)]
struct Place {
    target: Identifier,
    at: Coordinates,
    number: i64,
}

#[derive(Clone)]
struct Unit {
    address: Address,
    weight: u64,
    id: Option<NativeRef>,
}

type Sides<T> = [Vec<T>; 2];

impl Anchors {
    pub fn load(
        url: &str,
        connections: NonZeroUsize,
        catalog: &Catalog,
        snapshot: &Snapshot,
    ) -> Result<Self> {
        let mut wanted = BTreeSet::new();
        for (_, assertion) in snapshot.assertions(None, usize::MAX) {
            if owned(&assertion.record) {
                continue;
            }
            for Selection { root, selector, .. } in assertion.record.statement().selections() {
                let entry = catalog.find(fingerprint(root.as_str()));
                let targets = entry.map_or(&[][..], |entry| &catalog.get(entry).targets);
                let known = |target: &Identifier| targets.iter().any(|(known, _)| known == target);
                let target = selector.as_ref().map(|selector| &selector.target);
                wanted.extend(
                    target
                        .filter(|target| known(target))
                        .map(|target| (root.clone(), target.clone())),
                );
            }
        }
        let wanted = wanted.into_iter().collect::<Vec<_>>();
        let mut anchors = Self::default();
        with_observation_batches(
            url,
            connections,
            wanted.chunks(BATCH),
            |reader, batch| {
                let batch = batch.iter();
                batch
                    .map(|(root, target)| structure(reader, root, target))
                    .collect::<Result<Vec<_>>>()
            },
            |structures| {
                for structure in &structures {
                    anchors.add(structure);
                }
                Ok(())
            },
        )?;
        Ok(anchors)
    }

    /// Writes a contribution anew when its units have moved or weren't noted yet.
    pub fn follow(&self, record: &Record) -> Option<Record> {
        let statement = record.statement();
        let now = [self.units(&statement.left)?, self.units(&statement.right)?];
        let Some(noted) = noted(record, &now) else {
            return anchored(record, None, &now);
        };
        let found = noted.each_ref().map(|side| {
            let units = side.iter().map(|unit| self.find(unit));
            units.collect::<Vec<_>>()
        });
        let mut pairs = found.iter().flatten().zip(noted.iter().flatten());
        let moved = |found: &Option<Unit>, noted: &Unit| {
            let found = found.as_ref();
            found.is_some_and(|found| found.address != noted.address)
        };
        if !pairs.any(|(found, noted)| moved(found, noted)) {
            // Where nothing moved, a unit that is gone only got another ID.
            let ids = |units: &Sides<Unit>| {
                let units = units.iter().flatten();
                units.map(|unit| unit.id.clone()).collect::<Vec<_>>()
            };
            let mut units = noted.clone();
            for (unit, now) in units.iter_mut().flatten().zip(now.into_iter().flatten()) {
                unit.id = now.id.or(unit.id.take());
            }
            return (ids(&units) != ids(&noted)).then(|| anchored(record, None, &units))?;
        }
        let weights = noted.each_ref().map(|side| {
            let weights = side.iter().map(|unit| unit.weight);
            weights.collect::<Vec<_>>()
        });
        let [left, right] = found;
        let units = if weights[0] == weights[1] {
            let both = left.into_iter().zip(right);
            let (left, right) = both.filter_map(|(one, other)| one.zip(other)).unzip();
            [left, right]
        } else {
            let all = |side: Vec<_>| side.into_iter().collect::<Option<Vec<_>>>();
            [all(left)?, all(right)?]
        };
        let [left, right] = units.each_ref().map(|side| expression(side));
        let operator = statement.operator.as_str();
        anchored(record, Some(format!("{left} {operator} {right}")), &units)
    }

    fn add(&mut self, structure: &Structure) {
        for unit in &structure.units {
            let mut at = unit.at.clone();
            let number = at.remove(&structure.target);
            let number = number.and_then(|number| number.parse().ok());
            let (Some(number), Some(id)) = (number, &unit.reference) else {
                continue;
            };
            let place = Place {
                target: structure.target.clone(),
                at,
                number,
            };
            let address = Address {
                root: structure.root.clone(),
                place: Some(place),
            };
            self.insert(address, id.clone());
        }
    }

    fn insert(&mut self, address: Address, id: NativeRef) {
        self.places
            .insert((id.clone(), address.view()), address.clone());
        self.ids.insert(address, id);
    }

    /// The units on one side of a statement in its order, unless it leaves open which they are.
    fn units(&self, side: &Expression) -> Option<Vec<Unit>> {
        if side.composition == Composition::Collective {
            return None;
        }
        let mut units = Vec::new();
        for selection in &side.selections {
            units.extend(addresses(selection)?.into_iter().map(|address| Unit {
                id: self.ids.get(&address).cloned(),
                weight: selection.weight,
                address,
            }));
        }
        Some(units)
    }

    /// The same unit where it is now.
    fn find(&self, unit: &Unit) -> Option<Unit> {
        let address = match &unit.id {
            Some(id) => self.places.get(&(id.clone(), unit.address.view()))?,
            None => &unit.address,
        };
        Some(Unit {
            address: address.clone(),
            ..unit.clone()
        })
    }
}

impl Address {
    /// The order that the number belongs to, if the source keeps several.
    fn view(&self) -> Option<String> {
        let place = self.place.as_ref()?;
        let descriptor = selector(&self.root, place.target.as_str())?;
        let mut dimensions = descriptor.dimensions.iter();
        let (view, _) = dimensions.find(|(_, role)| *role == DimensionRole::View)?;
        place.at.get(*view).cloned()
    }

    fn precedes(&self, next: &Self) -> bool {
        self.place.as_ref().is_some_and(|place| {
            let expected = Place {
                number: place.number + 1,
                ..place.clone()
            };
            self.root == next.root && next.place == Some(expected)
        })
    }
}

fn addresses(selection: &Selection) -> Option<Vec<Address>> {
    if selection.slice.is_some() {
        return None;
    }
    let root = &selection.root;
    let Some(selector) = &selection.selector else {
        return Some(vec![Address {
            root: root.clone(),
            place: None,
        }]);
    };
    let mut at = Coordinates::new();
    let mut range = None;
    for (name, predicate) in &selector.predicates {
        match &predicate.value {
            Value::Scalar(value) if *name == selector.target => {
                let number = value.parse::<i64>().ok()?;
                range = Some(number..=number);
            }
            Value::Range { lower, upper } if *name == selector.target => {
                range = Some(lower.parse().ok()?..=upper.as_ref()?.parse().ok()?);
            }
            Value::Scalar(value) => {
                at.insert(name.clone(), value.clone());
            }
            Value::Set(_) | Value::Range { .. } => return None,
        }
    }
    let range = range.filter(|range| range.clone().nth(LONGEST).is_none())?;
    let addresses = range.map(|number| Address {
        root: root.clone(),
        place: Some(Place {
            target: selector.target.clone(),
            at: at.clone(),
            number,
        }),
    });
    Some(addresses.collect())
}

fn expression(units: &[Unit]) -> String {
    let runs = units
        .chunk_by(|one, next| one.weight == next.weight && one.address.precedes(&next.address));
    let selections = runs.map(|run| {
        let Address { root, place } = &run[0].address;
        let weight = match run[0].weight {
            1 => String::new(),
            weight => format!(" @{weight}"),
        };
        let place = place.as_ref().map(|place| {
            let last = place.number + run.len() as i64 - 1;
            (&place.target, &place.at, numbers(place.number, Some(last)))
        });
        let selection = match place {
            Some((target, at, numbers)) => selection(root, target, at, Some(numbers)),
            None => quote(root),
        };
        selection + &weight
    });
    let selections = selections.collect::<Vec<_>>();
    match selections.as_slice() {
        [only] => only.clone(),
        several => format!("[{}]", several.join(", ")),
    }
}

/// Puts the IDs of the units in front of a contribution, and possibly changes its statement.
fn anchored(record: &Record, statement: Option<String>, units: &Sides<Unit>) -> Option<Record> {
    if units.iter().flatten().all(|unit| unit.id.is_none()) {
        return None;
    }
    let mut text = record.format_without_annotation(ANCHORED);
    if let Some(statement) = statement {
        let statement = parse_record(&statement, Default::default()).ok()?;
        text = replace_statement(&text, statement.statement(), Default::default()).ok()?;
    }
    let record = parse_record(&text, Default::default()).ok()?;
    let word = |word: &str| Argument::Identifier(word.parse().expect("a valid word"));
    let mut arguments = vec![digest(&record)];
    for (side, units) in SIDES.iter().zip(units) {
        if units.iter().all(|unit| unit.id.is_none()) {
            continue;
        }
        arguments.push(word(side));
        let ids = units.iter().map(|unit| unit.id.as_ref());
        let ids = ids.collect::<Vec<_>>();
        let successive = |one: &Option<&NativeRef>, next: &Option<&NativeRef>| {
            let pair = one.zip(*next);
            pair.and_then(|(one, next)| Some((parts(one.as_str())?, parts(next.as_str())?)))
                .is_some_and(|((kind, number), next)| (kind, number + 1) == next)
        };
        arguments.extend(ids.chunk_by(successive).map(|run| match (run[0], run) {
            (None, _) => word(UNKNOWN),
            (Some(first), [_]) => Argument::Text(first.to_string()),
            (Some(first), _) => {
                let last = parts(first.as_str()).map(|(_, number)| number + run.len() as u64 - 1);
                Argument::Text(format!("{first}..{}", last.expect("a numbered ID")))
            }
        }));
    }
    let annotation = Annotation {
        name: ANCHORED.parse().expect("a valid annotation name"),
        arguments,
    };
    let record = parse_record(&format!("{annotation}\n{text}"), Default::default()).ok()?;
    evaluate(&record, &mut Default::default())
        .is_ok()
        .then_some(record)
}

/// Reads the IDs in front of a contribution, unless somebody changed its statement since.
fn noted(record: &Record, units: &Sides<Unit>) -> Option<Sides<Unit>> {
    let annotation = record.metadata().annotation(ANCHORED)?;
    let (statement, arguments) = annotation.arguments.split_first()?;
    if *statement != digest(record) {
        return None;
    }
    let mut ids = [Vec::new(), Vec::new()];
    let mut side = 0;
    for argument in arguments {
        match argument {
            Argument::Identifier(word) => {
                match SIDES.iter().position(|side| *side == word.as_str()) {
                    Some(found) => side = found,
                    None => ids[side].push(None),
                }
            }
            Argument::Text(run) => match run.rsplit_once("..") {
                Some((first, last)) => {
                    let (kind, first) = parts(first)?;
                    for number in (first..=last.parse().ok()?).take(LONGEST) {
                        ids[side].push(Some(format!("{kind}{number}").parse().ok()?));
                    }
                }
                None => ids[side].push(Some(run.parse().ok()?)),
            },
        }
    }
    let mut noted = units.clone();
    for (units, mut ids) in noted.iter_mut().zip(ids) {
        if ids.is_empty() {
            ids.resize(units.len(), None);
        }
        if ids.len() != units.len() {
            return None;
        }
        for (unit, id) in units.iter_mut().zip(ids) {
            unit.id = id;
        }
    }
    Some(noted)
}

fn digest(record: &Record) -> Argument {
    let statement = record.authored_statement();
    Argument::Text(Digest::of_bytes(statement.as_bytes()).to_string())
}

/// Splits an ID into its kind and number.
fn parts(id: &str) -> Option<(&str, u64)> {
    let (kind, digits) = id.split_at(id.trim_end_matches(|c: char| c.is_ascii_digit()).len());
    let number = digits.parse::<u64>().ok()?;
    (number.to_string() == digits).then_some((kind, number))
}

#[test]
fn contributions_follow_their_units() {
    let now = |units: &[(i64, u64)]| {
        let mut anchors = Anchors::default();
        for (number, id) in units {
            let part = "part".parse::<Identifier>().unwrap();
            let address = Address {
                root: "b://1".parse().unwrap(),
                place: Some(Place {
                    target: part,
                    at: Coordinates::new(),
                    number: *number,
                }),
            };
            anchors.insert(address, format!("b://part/{id}").parse().unwrap());
        }
        anchors
    };
    let parse = |text: &str| parse_record(text, Default::default()).unwrap();
    let statement = |record: &Record| record.authored_statement();
    let before = now(&[(1, 11), (2, 12), (3, 13), (4, 14)]);

    let written = parse("# Why\na://1 :: part(part=1..4) <=> b://1 :: part(part=1..4)");
    let noted = before.follow(&written).unwrap();
    assert_eq!(statement(&noted), statement(&written));
    assert!(noted.format().starts_with("# Why\n#[anchored \"sha256:"));
    assert!(noted.format().contains(" right \"b://part/11..14\"]\n"));
    assert!(before.follow(&noted).is_none());

    let renumbered = now(&[(1, 10), (2, 11), (3, 12), (4, 14)]);
    let moved = renumbered.follow(&noted).unwrap();
    assert_eq!(
        statement(&moved),
        "[a://1 :: part(part=1..2), a://1 :: part(part=4)] <=> b://1 :: part(part=2..4)"
    );
    assert!(renumbered.follow(&moved).is_none());

    let replaced = now(&[(1, 21), (2, 22), (3, 23), (4, 14)]);
    let same = replaced.follow(&noted).unwrap();
    assert_eq!(statement(&same), statement(&noted));
    assert!(
        same.format()
            .contains(" \"b://part/21..23\" \"b://part/14\"]\n")
    );

    let edited = noted.format().replace("part=1..4", "part=2..3");
    let edited = renumbered.follow(&parse(&edited)).unwrap();
    assert!(edited.format().contains(" right \"b://part/11..12\"]\n"));

    let double = before.follow(&parse(
        "a://1 :: part(part=1) @2 <=> b://1 :: part(part=1..2)",
    ));
    let double = renumbered.follow(&double.unwrap()).unwrap();
    assert_eq!(
        statement(&double),
        "a://1 :: part(part=1) @2 <=> b://1 :: part(part=2..3)"
    );
}
