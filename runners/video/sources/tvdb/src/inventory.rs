use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use trakkin_mappings_source::{
    Discovered, Page, TaskDescriptor,
    http::{array, id},
};

use crate::{Deletion, TaskStage, Tvdb, UPDATE_OVERLAP, complete_season_base, next_page};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CatalogueCursor {
    kind: usize,
    page: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdatesCursor {
    page: u64,
    since: i64,
}

struct UpdateEvent {
    deletion: Option<Value>,
    parent: Option<String>,
    hash: String,
    timestamp: Option<i64>,
}

impl Tvdb {
    pub(super) fn catalogue(&mut self, cursor: &Value) -> Result<Page> {
        let first = Self::DOMAINS
            .iter()
            .position(|domain| self.domains.contains(domain))
            .unwrap();
        let CatalogueCursor { kind, page } = if cursor.is_null() {
            CatalogueCursor {
                kind: first,
                page: 0,
            }
        } else {
            serde_json::from_value(cursor.clone()).context("Invalid TVDB catalogue cursor")?
        };
        let (media_type, prefix) = match kind {
            0 => ("movies", "movie"),
            1 => ("series", "series"),
            2 => ("seasons", "season"),
            3 => ("episodes", "episode"),
            _ => anyhow::bail!("Invalid TVDB catalogue cursor"),
        };
        ensure!(
            self.domains.contains(prefix),
            "TVDB catalogue cursor belongs to another domain"
        );
        let result = self.get(
            &format!("GET /{media_type}"),
            &format!("/{media_type}"),
            &[("page", page.to_string())],
        )?;
        let mut changes = Vec::new();
        for record in array(&result, "data")? {
            let key = format!("{prefix}:{}", id(record, "id")?);
            let mut descriptor = TaskDescriptor::default();
            if matches!(prefix, "season" | "episode")
                && let Some(parent) = record["seriesId"].as_u64().filter(|id| *id > 0)
            {
                descriptor.parent = Some(format!("series:{parent}"));
            }
            if prefix == "season" && complete_season_base(record) {
                descriptor.stage = Some(json!(TaskStage::CatalogueSeason {
                    record: serde_json::to_string(record)?,
                }));
            } else if matches!(prefix, "season" | "episode") {
                descriptor.stage = Some(json!(TaskStage::CatalogueChild));
            }
            changes.push(Discovered::acquire(key, descriptor));
        }
        let next = next_page(&result, page)?
            .map(|page| CatalogueCursor { kind, page })
            .or_else(|| {
                Self::DOMAINS
                    .iter()
                    .enumerate()
                    .skip(kind + 1)
                    .find(|(_, domain)| self.domains.contains(domain))
                    .map(|(kind, _)| CatalogueCursor { kind, page: 0 })
            });
        Ok(Page {
            changes,
            drain_before_next: prefix == "series"
                && next.as_ref().is_some_and(|next| next.kind != kind),
            next: next.map(serde_json::to_value).transpose()?,
            ..Page::default()
        })
    }

    pub(super) fn changes(&mut self, watermark: i64, cursor: &Value) -> Result<Page> {
        let mut repairs = Vec::new();
        let UpdatesCursor { page, since } = if cursor.is_null() {
            UpdatesCursor {
                page: 0,
                since: watermark.saturating_sub(UPDATE_OVERLAP),
            }
        } else {
            serde_json::from_value(cursor.clone()).context("Invalid TVDB update cursor")?
        };
        let mut params = vec![("since", since.to_string()), ("page", page.to_string())];
        if let Some(domain) = self.single_domain().filter(|domain| *domain != "series") {
            let kind = match domain {
                "movie" => "movies",
                "season" => "seasons",
                "episode" => "episodes",
                _ => unreachable!(),
            };
            params.push(("type", kind.into()));
        }
        let result = self.get("GET /updates", "/updates", &params)?;
        let mut events = BTreeMap::<String, Vec<UpdateEvent>>::new();
        let mut merges = BTreeSet::new();
        for update in array(&result, "data")? {
            if self.domains.contains("series")
                && (update["recordType"] == "seasontypes" || update["entityType"] == "seasontypes")
            {
                repairs.push(format!(
                    "season-types:{}",
                    trakkin_mappings_source::content_hash(update)?
                ));
                continue;
            }
            let Some(kind) = update["recordType"]
                .as_str()
                .and_then(record_kind)
                .or_else(|| update["entityType"].as_str().and_then(record_kind))
            else {
                continue;
            };
            let key = format!("{kind}:{}", id(update, "recordId")?);
            if !self.domains.contains(kind)
                && !(self.domains.contains("series") && matches!(kind, "season" | "episode"))
            {
                continue;
            }
            let hash = trakkin_mappings_source::content_hash(update)?;
            let parent = update["seriesId"]
                .as_u64()
                .filter(|id| *id > 0)
                .map(|parent| format!("series:{parent}"));
            let method = update["methodInt"]
                .as_u64()
                .context("Missing TVDB update method")?;
            ensure!((1..=3).contains(&method), "Unknown TVDB update method");
            let deletion = if method == 3 {
                if let Some(target) = update["mergeToId"].as_u64().filter(|target| *target > 0)
                    && let Some(kind) = record_kind(update["mergeToType"].as_str().unwrap_or(""))
                {
                    merges.insert(format!("{kind}:{target}"));
                }
                Some(update.clone())
            } else {
                None
            };
            events.entry(key).or_default().push(UpdateEvent {
                deletion,
                parent,
                hash,
                timestamp: update["timeStamp"].as_i64().filter(|stamp| *stamp >= 0),
            });
        }
        let mut changes = BTreeMap::new();
        for (key, events) in events {
            let descriptor = normalize_events(&events)?;
            changes.insert(key, descriptor);
        }
        for key in merges {
            changes.entry(key).or_default().parent = None;
        }
        let next = next_page(&result, page)?
            .map(|page| serde_json::to_value(UpdatesCursor { page, since }))
            .transpose()?;
        Ok(Page {
            changes: changes
                .into_iter()
                .map(|(key, task)| Discovered::acquire(key, task))
                .collect(),
            next,
            repairs,
            ..Page::default()
        })
    }
}

fn normalize_events(events: &[UpdateEvent]) -> Result<TaskDescriptor> {
    let timestamp = events.iter().filter_map(|event| event.timestamp).max();
    let candidates: Vec<_> = events
        .iter()
        .filter(|event| event.timestamp.is_none() || event.timestamp == timestamp)
        .collect();
    let selected = candidates
        .iter()
        .max_by_key(|event| (event.timestamp, event.hash.as_str()))
        .context("Missing TVDB update event")?;
    let deleted = selected.deletion.is_some();
    let parent = selected.parent.as_deref();
    let ambiguous = candidates
        .iter()
        .any(|event| event.deletion.is_some() != deleted || event.parent.as_deref() != parent);
    let hashes: BTreeSet<_> = candidates.iter().map(|event| event.hash.as_str()).collect();
    let event = if hashes.len() == 1 {
        hashes.first().unwrap().to_string()
    } else {
        trakkin_mappings_source::content_hash(&json!(hashes))?
    };
    let (parent, deletion) = if ambiguous {
        (None, None)
    } else {
        let mut parent = selected.parent.clone();
        let deletion = selected.deletion.clone().map(|record| Deletion {
            record,
            parent: parent.take(),
        });
        (parent, deletion)
    };
    Ok(TaskDescriptor {
        parent,
        observation: trakkin_mappings_source::TaskObservation {
            observed_at: timestamp
                .filter(|_| !ambiguous && candidates.iter().all(|event| event.timestamp.is_some())),
            ..Default::default()
        },
        stage: Some(json!(TaskStage::Update {
            fingerprint: event,
            deletion,
        })),
        ..TaskDescriptor::default()
    })
}

fn record_kind(kind: &str) -> Option<&'static str> {
    match kind {
        "movie" | "movies" => Some("movie"),
        "series" => Some("series"),
        "season" | "seasons" => Some("season"),
        "episode" | "episodes" => Some("episode"),
        _ => None,
    }
}
