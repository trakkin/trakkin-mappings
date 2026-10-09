use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TaskDescriptor {
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub metadata: Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub require_current_parent: bool,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub deletion: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub stage: Option<Value>,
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
    pub members: Option<Vec<String>>,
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

    fn apply_routing_hints(&mut self, next: &Self) {
        self.metadata.extend(next.metadata.clone());
        if next.parent.is_some() {
            self.metadata.remove("parent");
        }
        if next.parent.is_some() || next.metadata.contains_key("parent") {
            self.parent.clone_from(&next.parent);
        }
    }

    pub(crate) fn apply_observation(&mut self, next: &Self) {
        self.require_current_parent |= next.require_current_parent;
        self.apply_routing_hints(next);
        self.deletion.clone_from(&next.deletion);
        self.stage.clone_from(&next.stage);
    }

    pub(crate) fn conflicting_observation(&self, next: &Self) -> bool {
        self.stage != next.stage || self.deletion != next.deletion
    }

    pub(crate) fn require_current_observation(&mut self) {
        self.stage = None;
        self.deletion = None;
    }

    pub(crate) fn merge_pending(&mut self, next: &Self) {
        let conflict = self.conflicting_observation(next);
        self.require_current_parent |= next.require_current_parent;
        self.apply_routing_hints(next);
        if conflict {
            self.require_current_observation();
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
            members: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn pending_merge_drops_conflicting_lifecycle_hints() {
        let mut first = TaskDescriptor {
            parent: Some("tv:old".into()),
            stage: Some(json!({"route":"old"})),
            deletion: Some(json!({"reason":"removed"})),
            ..TaskDescriptor::default()
        };
        let second = TaskDescriptor {
            parent: Some("tv:new".into()),
            stage: Some(json!({"route":"new"})),
            ..TaskDescriptor::default()
        };
        first.merge_pending(&second);
        assert_eq!(first.parent.as_deref(), Some("tv:new"));
        assert!(first.stage.is_none());
        assert!(first.deletion.is_none());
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
        descriptor.deletion = Some(Value::Null);
        let decoded: TaskDescriptor = serde_json::from_value(json!(descriptor)).unwrap();
        assert_eq!(decoded, descriptor);
        assert_eq!(decoded.record_metadata(), raw);
    }
}
