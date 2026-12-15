use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use trakkin_mappings_language::{
    Composition, Expression, Identifier, NativeRef, Record, Selection, Selector, Value,
};

use super::{
    Observation, Structure, observation_key, structure::build_structure, target_descriptor,
};
use crate::storage::{Input, ObservationReader, Pins, Record as NativeRecord};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    MissingRecord,
    UnavailableStructure,
    UnknownTarget,
    UnknownDimension,
    MissingDimension,
    MissingPosition,
    DuplicateCoordinate,
    UnevenProgress,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Finding {
    pub kind: FindingKind,
    pub reference: NativeRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Identifier>,
    pub message: String,
}

type Saved<T> = Result<T, String>;

pub struct Checker<'a, 'snapshot> {
    reader: &'a mut ObservationReader<'snapshot>,
    pins: Option<&'a Pins>,
    observations: BTreeMap<NativeRef, Saved<Option<NativeRecord>>>,
    structures: BTreeMap<(NativeRef, Identifier), (Saved<Structure>, Vec<Input>)>,
}

enum Extent {
    Finite(usize),
    Open(Option<usize>),
}

impl Finding {
    fn new(reference: &NativeRef, kind: FindingKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            reference: reference.clone(),
            target: None,
            message: message.into(),
        }
    }

    fn within(self, target: &Identifier) -> Self {
        Self {
            target: Some(target.clone()),
            ..self
        }
    }

    pub fn informational(&self) -> bool {
        self.kind == FindingKind::UnevenProgress
    }

    pub fn unavailable(&self) -> bool {
        self.kind == FindingKind::UnavailableStructure
    }
}

pub fn check(record: &Record, reader: &mut ObservationReader<'_>) -> Vec<Finding> {
    Checker::new(reader).check(record)
}

impl<'a, 'snapshot> Checker<'a, 'snapshot> {
    pub fn new(reader: &'a mut ObservationReader<'snapshot>) -> Self {
        Self {
            reader,
            pins: None,
            observations: BTreeMap::new(),
            structures: BTreeMap::new(),
        }
    }

    pub fn pinned(mut self, pins: &'a Pins) -> Self {
        self.pins = Some(pins);
        self
    }

    pub fn inputs(&self, record: &Record) -> Option<Vec<Input>> {
        let mut inputs = Vec::new();
        for selection in record.statement().selections() {
            inputs.extend(self.selection_inputs(selection)?);
        }
        inputs.sort_unstable();
        inputs.dedup();
        Some(inputs)
    }

    fn selection_inputs(&self, selection: &Selection) -> Option<Vec<Input>> {
        let target = selection.selector.as_ref().map(|selector| &selector.target);
        self.structure_inputs(&selection.root, target)
    }

    pub fn structure_inputs(
        &self,
        root: &NativeRef,
        target: Option<&Identifier>,
    ) -> Option<Vec<Input>> {
        let present = self.observations.get(root)?.as_ref().ok()?.as_ref();
        let mut inputs = vec![Input {
            source: root.namespace().into(),
            key: observation_key(root).ok()?,
            revision: present.map(|record| record.revision),
        }];
        if let Some(target) = target {
            let (structure, read) = self.structures.get(&(root.clone(), target.clone()))?;
            structure.as_ref().ok()?;
            inputs.extend(read.iter().cloned());
        }
        Some(inputs)
    }

    pub fn structure(
        &mut self,
        root: &NativeRef,
        target: &Identifier,
    ) -> Result<Structure, String> {
        let key = observation_key(root).map_err(|error| error.to_string())?;
        self.built(root, &key, target)
            .cloned()
            .map_err(|finding| finding.message)
    }

    fn built(
        &mut self,
        root: &NativeRef,
        key: &str,
        target: &Identifier,
    ) -> Result<&Structure, Finding> {
        use FindingKind::*;
        let record = self
            .observations
            .entry(root.clone())
            .or_insert_with(|| {
                self.reader
                    .get(root.namespace(), key)
                    .map_err(|error| error.to_string())
            })
            .as_ref()
            .map_err(|error| Finding::new(root, UnavailableStructure, error.clone()))?
            .as_ref()
            .filter(|record| !record.deleted)
            .ok_or_else(|| Finding::new(root, MissingRecord, "no present native observation"))?;
        let (structure, _) = self
            .structures
            .entry((root.clone(), target.clone()))
            .or_insert_with(|| {
                let built = Observation::project(root, record).map(|observation| {
                    self.reader
                        .recording(|reader| build_structure(reader, &observation, record, target))
                });
                match built {
                    Ok((built, inputs)) => (built.map_err(|error| error.to_string()), inputs),
                    Err(error) => (Err(error.to_string()), Vec::new()),
                }
            });
        structure
            .as_ref()
            .map_err(|error| Finding::new(root, UnavailableStructure, error.clone()).within(target))
    }

    pub fn prefetch<'r>(&mut self, records: impl IntoIterator<Item = &'r Record>) -> Result<()> {
        let mut sources = BTreeMap::<_, BTreeMap<_, _>>::new();
        for root in records
            .into_iter()
            .flat_map(|record| record.statement().selections().map(|s| &s.root))
        {
            if !self.observations.contains_key(root)
                && let Ok(key) = observation_key(root)
            {
                sources
                    .entry(root.namespace())
                    .or_default()
                    .insert(key, root);
            }
        }
        for (source, keys) in sources {
            for batch in keys
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .chunks(256)
            {
                let mut native = self
                    .reader
                    .get_many(source, batch)?
                    .into_iter()
                    .map(|record| (record.key.clone(), record))
                    .collect::<BTreeMap<_, _>>();
                for key in batch {
                    self.observations
                        .insert(keys[*key].clone(), Ok(native.remove(*key)));
                }
            }
        }
        Ok(())
    }

    pub fn check(&mut self, record: &Record) -> Vec<Finding> {
        let mut findings = Vec::new();
        let left = self.check_operand(&record.statement().left, &mut findings);
        let right = self.check_operand(&record.statement().right, &mut findings);
        if let Some(((left, root), (right, _))) = left.zip(right)
            && left != right
        {
            findings.push(Finding::new(
                root,
                FindingKind::UnevenProgress,
                format!("open tails have reached different offsets ({left} vs {right})"),
            ));
        }
        findings
    }

    fn check_operand<'r>(
        &mut self,
        operand: &'r Expression,
        findings: &mut Vec<Finding>,
    ) -> Option<(i128, &'r NativeRef)> {
        let mut weighted = 0;
        let mut tail = None;
        let mut all_present = true;
        for (index, selection) in operand.selections.iter().enumerate() {
            match self.check_selection(selection) {
                Ok(Extent::Finite(count)) => {
                    weighted += (count as i128) * i128::from(selection.weight)
                }
                Ok(Extent::Open(Some(count))) if index + 1 == operand.selections.len() => {
                    tail = Some((
                        weighted + (count as i128) * i128::from(selection.weight),
                        &selection.root,
                    ));
                }
                Ok(Extent::Open(_)) => (),
                Err(finding) => {
                    all_present = false;
                    findings.push(finding);
                }
            }
        }
        tail.filter(|_| all_present && operand.composition != Composition::Collective)
    }

    fn check_selection(&mut self, selection: &Selection) -> Result<Extent, Finding> {
        let measured = self.measure_selection(selection);
        let changed = self.pins.is_some_and(|pins| {
            self.selection_inputs(selection)
                .is_some_and(|inputs| !pins.admits_all(&inputs))
        });
        if !changed {
            return measured;
        }
        let finding = Finding::new(
            &selection.root,
            FindingKind::UnavailableStructure,
            "a record it reads changed after the pinned source revision",
        );
        Err(match &selection.selector {
            Some(selector) => finding.within(&selector.target),
            None => finding,
        })
    }

    fn measure_selection(&mut self, selection: &Selection) -> Result<Extent, Finding> {
        use FindingKind::*;
        let root = &selection.root;
        let key = observation_key(root)
            .map_err(|error| Finding::new(root, MissingRecord, error.to_string()))?;
        let record = self
            .observations
            .entry(root.clone())
            .or_insert_with(|| {
                self.reader
                    .get(root.namespace(), &key)
                    .map_err(|error| error.to_string())
            })
            .as_ref()
            .map_err(|error| Finding::new(root, UnavailableStructure, error.clone()))?
            .as_ref()
            .filter(|record| !record.deleted)
            .ok_or_else(|| Finding::new(root, MissingRecord, "no present native observation"))?;
        let observation = Observation::project(root, record)
            .map_err(|error| Finding::new(root, UnavailableStructure, error.to_string()))?;
        let Some(selector) = &selection.selector else {
            return Ok(Extent::Finite(1));
        };
        let descriptor = target_descriptor(
            root,
            observation.kind.unwrap_or_default(),
            selector.target.as_str(),
        )
        .ok_or_else(|| {
            Finding::new(
                root,
                UnknownTarget,
                format!("unknown target {}", selector.target),
            )
        })?;
        if let Some(name) = selector.predicates.keys().find(|name| {
            !descriptor
                .dimensions
                .iter()
                .any(|(d, _)| *d == name.as_str())
        }) {
            return Err(Finding::new(
                root,
                UnknownDimension,
                format!("unknown dimension {name}"),
            ));
        }
        if let Some((name, _)) = descriptor
            .dimensions
            .iter()
            .find(|(name, _)| !selector.predicates.keys().any(|dim| dim.as_str() == *name))
        {
            return Err(Finding::new(
                root,
                MissingDimension,
                format!("coordinate requires {name}"),
            ));
        }
        let structure = self.built(root, &key, &selector.target)?;
        selected_extent(selector, structure)
    }
}

fn selected_extent(selector: &Selector, structure: &Structure) -> Result<Extent, Finding> {
    use FindingKind::*;
    let finding = |kind, message| Finding::new(&structure.root, kind, message);
    let mut range = None;
    let mut fixed = Vec::new();
    let mut expected = 1usize;
    for (name, predicate) in &selector.predicates {
        match &predicate.value {
            Value::Range { lower, upper } => {
                let invalid = || {
                    finding(
                        MissingPosition,
                        format!("{name} bounds are outside the saved coordinate space"),
                    )
                };
                let start = lower.parse::<i64>().map_err(|_| invalid())?;
                let last = upper
                    .as_deref()
                    .map(str::parse::<i64>)
                    .transpose()
                    .map_err(|_| invalid())?;
                range = Some((name, start, last));
            }
            Value::Scalar(value) => fixed.push((name, std::slice::from_ref(value))),
            Value::Set(values) => {
                expected = expected.saturating_mul(values.len());
                fixed.push((name, values.as_slice()));
            }
        }
    }
    let duplicate = || {
        finding(
            DuplicateCoordinate,
            format!("{} selects duplicate coordinates", selector.target),
        )
    };
    let mut lanes = BTreeMap::<_, BTreeSet<_>>::new();
    let mut points = BTreeSet::new();
    for unit in &structure.units {
        if !fixed.iter().all(|(name, values)| {
            unit.at
                .get(*name)
                .is_some_and(|value| values.contains(value))
        }) {
            continue;
        }
        if let Some((name, start, last)) = range {
            let Some(position) = unit
                .at
                .get(name)
                .and_then(|value| value.parse::<i64>().ok())
            else {
                continue;
            };
            if position < start || last.is_some_and(|last| position > last) {
                continue;
            }
            let scope = fixed
                .iter()
                .map(|(name, _)| &unit.at[*name])
                .collect::<Vec<_>>();
            if !lanes.entry(scope).or_default().insert(position) {
                return Err(duplicate());
            }
        } else if !points.insert(&unit.at) {
            return Err(duplicate());
        }
    }
    if let Some((name, start, last)) = range {
        let covers = |positions: &BTreeSet<i64>| {
            last.map_or_else(
                || positions.contains(&start),
                |last| i128::from(last) - i128::from(start) + 1 == positions.len() as i128,
            )
        };
        if lanes.len() != expected || !lanes.values().all(covers) {
            return Err(finding(
                MissingPosition,
                format!("not all required {name} positions are present"),
            ));
        }
        if last.is_some() {
            return Ok(Extent::Finite(lanes.values().map(BTreeSet::len).sum()));
        }
        let contiguous = lanes
            .into_values()
            .next()
            .filter(|_| expected == 1)
            .map(|positions| {
                positions
                    .into_iter()
                    .enumerate()
                    .take_while(|(offset, position)| {
                        i128::from(*position) == i128::from(start) + *offset as i128
                    })
                    .count()
            });
        return Ok(Extent::Open(contiguous));
    }
    if points.len() != expected {
        return Err(finding(
            MissingPosition,
            format!(
                "not all selected {} coordinates are present",
                selector.target
            ),
        ));
    }
    Ok(Extent::Finite(points.len()))
}
