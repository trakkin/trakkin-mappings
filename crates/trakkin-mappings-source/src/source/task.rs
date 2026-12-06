use std::{cmp::Ordering, collections::BTreeSet};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AcquisitionIntent {
    Metadata,
    Membership,
    ExternalIdentifiers,
    Ordering,
    Full,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AcquisitionRequirements {
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub intents: BTreeSet<AcquisitionIntent>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub affected: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub windows: BTreeSet<ChangeWindow>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TaskDescriptor {
    #[serde(skip_serializing_if = "AcquisitionRequirements::is_empty")]
    pub requirements: AcquisitionRequirements,
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub metadata: Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(skip_serializing_if = "ParentBinding::is_empty")]
    pub binding: ParentBinding,
    #[serde(skip_serializing_if = "TaskTrigger::is_empty")]
    pub trigger: TaskTrigger,
    #[serde(skip_serializing_if = "TaskObservation::is_empty")]
    pub observation: TaskObservation,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub stage: Option<Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ParentBinding {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_parents: Option<BTreeSet<String>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub resolve_parent: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub require_current_parent: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationKind {
    Repair,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TaskTrigger {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub parent_refresh: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_move: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verification: Option<VerificationKind>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TaskObservation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub deletion: Option<Value>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
pub struct ChangeWindow {
    pub from: Option<i64>,
    pub until: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct TaskRequest {
    pub key: String,
    pub descriptor: TaskDescriptor,
}

#[derive(Clone, Debug)]
pub struct AcquisitionRequest {
    pub task: TaskRequest,
    pub root: String,
    pub stored: Option<Value>,
    pub members: Option<Vec<String>>,
}

impl AcquisitionRequirements {
    fn is_empty(&self) -> bool {
        self.intents.is_empty() && self.affected.is_empty() && self.windows.is_empty()
    }

    fn covers(&self, other: &Self) -> bool {
        (self.intents.contains(&AcquisitionIntent::Full) || other.intents.is_subset(&self.intents))
            && other.affected.is_subset(&self.affected)
            && other.windows.is_subset(&self.windows)
    }

    fn merge(&mut self, other: &Self) {
        self.intents.extend(&other.intents);
        if self.intents.contains(&AcquisitionIntent::Full) {
            self.intents
                .retain(|intent| *intent == AcquisitionIntent::Full);
        }
        self.affected.extend(other.affected.iter().cloned());
        self.windows.extend(&other.windows);
    }
}

impl ParentBinding {
    fn is_empty(&self) -> bool {
        self.previous_parents.is_none() && !self.resolve_parent && !self.require_current_parent
    }
}

impl TaskTrigger {
    fn is_empty(&self) -> bool {
        !self.parent_refresh && self.parent_move.is_none() && self.verification.is_none()
    }
}

impl TaskObservation {
    fn is_empty(&self) -> bool {
        self.observed_at.is_none() && self.deletion.is_none()
    }
}

impl TaskDescriptor {
    pub(crate) fn from_metadata(mut metadata: Map<String, Value>) -> Self {
        let parent = metadata
            .get("parent")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if parent.is_some() {
            metadata.remove("parent");
        }
        Self {
            parent,
            metadata,
            ..Self::default()
        }
    }

    pub(crate) fn record_metadata(&self) -> Value {
        let mut metadata = self.metadata.clone();
        if let Some(parent) = &self.parent {
            metadata.insert("parent".into(), Value::String(parent.clone()));
        }
        Value::Object(metadata)
    }

    pub fn require(&mut self, intent: AcquisitionIntent) {
        if intent == AcquisitionIntent::Full {
            self.requirements.intents.clear();
        }
        if !self.requirements.intents.contains(&AcquisitionIntent::Full) {
            self.requirements.intents.insert(intent);
        }
    }

    pub fn requires_full(&self) -> bool {
        self.requirements.intents.contains(&AcquisitionIntent::Full)
    }

    fn merge_common(&mut self, next: &Self) {
        self.requirements.merge(&next.requirements);
        if let Some(parents) = &next.binding.previous_parents {
            self.binding
                .previous_parents
                .get_or_insert_with(BTreeSet::new)
                .extend(parents.iter().cloned());
        }
        self.trigger.verification = self.trigger.verification.or(next.trigger.verification);
        self.trigger.parent_refresh |= next.trigger.parent_refresh;
        self.binding.resolve_parent |= next.binding.resolve_parent;
        self.binding.require_current_parent |= next.binding.require_current_parent;
    }

    fn apply_routing_hints(&mut self, next: &Self) {
        self.metadata.extend(next.metadata.clone());
        if next.parent.is_some() {
            self.metadata.remove("parent");
        }
        if next.parent.is_some() || next.metadata.contains_key("parent") {
            self.parent.clone_from(&next.parent);
        }
        if next.trigger.parent_move.is_some() {
            self.trigger
                .parent_move
                .clone_from(&next.trigger.parent_move);
        }
    }

    fn apply_lifecycle(&mut self, next: &Self) {
        self.observation.clone_from(&next.observation);
        self.stage.clone_from(&next.stage);
    }

    pub(crate) fn apply_observation(&mut self, next: &Self) {
        self.merge_common(next);
        self.apply_routing_hints(next);
        self.apply_lifecycle(next);
    }

    pub(crate) fn observation_order(&self, next: &Self) -> Option<Ordering> {
        self.observation
            .observed_at
            .zip(next.observation.observed_at)
            .map(|(left, right)| left.cmp(&right))
    }

    pub(crate) fn conflicting_observation(&self, next: &Self) -> bool {
        let uncertain_order = matches!(self.observation_order(next), None | Some(Ordering::Equal));
        uncertain_order
            && (self.stage != next.stage || self.observation.deletion != next.observation.deletion)
    }

    pub(crate) fn covers(&self, next: &Self) -> bool {
        let boundary_covers = match (self.observation.observed_at, next.observation.observed_at) {
            (_, None) => true,
            (Some(done), Some(incoming)) => done >= incoming,
            (None, Some(_)) => false,
        };
        boundary_covers
            && self.requirements.covers(&next.requirements)
            && self.stage == next.stage
            && self.observation.deletion == next.observation.deletion
            && next
                .metadata
                .iter()
                .all(|(key, value)| self.metadata.get(key) == Some(value))
            && next
                .parent
                .as_ref()
                .is_none_or(|parent| self.parent.as_ref() == Some(parent))
            && next
                .trigger
                .parent_move
                .as_ref()
                .is_none_or(|reason| self.trigger.parent_move.as_ref() == Some(reason))
            && next
                .binding
                .previous_parents
                .as_ref()
                .is_none_or(|parents| {
                    self.binding
                        .previous_parents
                        .as_ref()
                        .is_some_and(|covered| parents.is_subset(covered))
                })
            && (!next.binding.resolve_parent || self.binding.resolve_parent)
            && (!next.binding.require_current_parent || self.binding.require_current_parent)
    }

    pub(crate) fn require_current_observation(&mut self) {
        self.observation.observed_at = None;
        self.stage = None;
        self.observation.deletion = None;
    }

    pub(crate) fn merge_pending(&mut self, next: &Self) {
        let order = self.observation_order(next);
        let conflict = self.conflicting_observation(next);
        if let (Some(left), Some(right)) = (&self.parent, &next.parent)
            && left != right
        {
            self.binding
                .previous_parents
                .get_or_insert_with(BTreeSet::new)
                .extend([left.clone(), right.clone()]);
        }
        self.merge_common(next);
        if order != Some(Ordering::Greater) {
            self.apply_routing_hints(next);
        }
        match order {
            Some(Ordering::Less) => self.apply_lifecycle(next),
            Some(Ordering::Greater) => {}
            _ if conflict => self.require_current_observation(),
            _ => {
                self.observation.observed_at = self
                    .observation
                    .observed_at
                    .or(next.observation.observed_at)
            }
        }
    }
}

pub(super) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

impl AcquisitionRequest {
    pub fn new(root: impl Into<String>, task: TaskRequest) -> Self {
        Self {
            task,
            root: root.into(),
            stored: None,
            members: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn pending_merge_unions_work_and_drops_conflicting_route_and_lifecycle_hints() {
        let mut first = TaskDescriptor {
            parent: Some("tv:old".into()),
            stage: Some(json!({"route":"old"})),
            observation: TaskObservation {
                deletion: Some(json!({"reason":"removed"})),
                ..TaskObservation::default()
            },
            ..TaskDescriptor::default()
        };
        let early = ChangeWindow {
            from: Some(10),
            until: 20,
        };
        let late = ChangeWindow {
            from: Some(30),
            until: 40,
        };
        first.require(AcquisitionIntent::Metadata);
        first.requirements.windows.insert(early);
        first.requirements.affected.insert("episode:101".into());
        let mut second = TaskDescriptor {
            parent: Some("tv:new".into()),
            stage: Some(json!({"route":"new"})),
            ..TaskDescriptor::default()
        };
        second.require(AcquisitionIntent::Membership);
        second.requirements.windows.insert(late);
        second.requirements.affected.insert("episode:102".into());
        first.merge_pending(&second);
        assert_eq!(
            first.requirements.intents,
            [AcquisitionIntent::Metadata, AcquisitionIntent::Membership].into()
        );
        assert_eq!(
            first.requirements.affected,
            ["episode:101".into(), "episode:102".into()].into()
        );
        assert_eq!(first.requirements.windows, [early, late].into());
        assert_eq!(
            first.binding.previous_parents,
            Some(["tv:old".into(), "tv:new".into()].into())
        );
        assert!(first.stage.is_none());
        assert!(first.observation.deletion.is_none());
        first.require(AcquisitionIntent::Full);
        first.merge_pending(&second);
        assert_eq!(first.requirements.intents, [AcquisitionIntent::Full].into());
        assert_eq!(first.requirements.windows, [early, late].into());
    }

    #[test]
    fn newer_provider_events_win_independent_of_capture_order() {
        let deleted = TaskDescriptor {
            observation: TaskObservation {
                observed_at: Some(20),
                deletion: Some(json!({"reason":"merge","target":200})),
            },
            stage: Some(json!({"event":"merge"})),
            ..TaskDescriptor::default()
        };
        let older = TaskDescriptor {
            observation: TaskObservation {
                observed_at: Some(10),
                ..TaskObservation::default()
            },
            stage: Some(json!({"event":"edit"})),
            ..TaskDescriptor::default()
        };
        let mut result = older.clone();
        result.merge_pending(&deleted);
        assert_eq!(result, deleted);
        result.merge_pending(&older);
        assert_eq!(result, deleted);

        let same_time = TaskDescriptor {
            observation: TaskObservation {
                observed_at: Some(20),
                ..TaskObservation::default()
            },
            ..older
        };
        result.merge_pending(&same_time);
        assert!(result.observation.observed_at.is_none());
        assert!(result.observation.deletion.is_none());
        assert!(result.stage.is_none());
    }

    #[test]
    fn completed_acquisition_requires_scope_and_observation_coverage() {
        let mut completed = TaskDescriptor::default();
        completed.require(AcquisitionIntent::Full);
        completed.requirements.affected.insert("season:1".into());
        completed.requirements.windows.insert(ChangeWindow {
            from: Some(10),
            until: 20,
        });
        completed.observation.observed_at = Some(25);

        let mut requested = completed.clone();
        requested.requirements.intents = [AcquisitionIntent::Membership].into();
        requested.observation.observed_at = Some(24);
        assert!(completed.covers(&requested));

        requested.observation.observed_at = Some(26);
        assert!(!completed.covers(&requested));
        requested.observation.observed_at = None;
        requested.requirements.affected.insert("season:2".into());
        assert!(!completed.covers(&requested));
        requested.requirements.affected.remove("season:2");
        requested.requirements.windows.insert(ChangeWindow {
            from: Some(20),
            until: 30,
        });
        assert!(!completed.covers(&requested));
    }

    #[test]
    fn task_descriptor_preserves_raw_metadata_and_explicit_null_deletions() {
        let raw = json!({
            "parent":"media:1", "annotation":null,
            "extension":{"name":"日本語 \u{1f3ac}","value":null}
        });
        let mut descriptor = TaskDescriptor::from_metadata(raw.as_object().unwrap().clone());
        assert_eq!(descriptor.parent.as_deref(), Some("media:1"));
        assert_eq!(descriptor.record_metadata(), raw);
        descriptor.observation.deletion = Some(Value::Null);
        let decoded: TaskDescriptor = serde_json::from_value(json!(descriptor)).unwrap();
        assert_eq!(decoded, descriptor);
        assert_eq!(decoded.record_metadata(), raw);
    }
}
