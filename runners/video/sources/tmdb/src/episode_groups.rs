use trakkin_mappings_source::AcquisitionRequest;

use crate::*;

#[derive(Default)]
pub(super) struct GroupChanges {
    all: bool,
    ids: BTreeSet<String>,
}

#[derive(Default, Serialize)]
#[serde(transparent)]
pub(super) struct GroupInventory(BTreeMap<String, String>);

impl GroupChanges {
    pub fn observe(&mut self, key: &str, change: &Value) {
        if key == "episode_group" {
            self.all = true;
            return;
        }
        let Some(items) = change["items"].as_array().filter(|items| !items.is_empty()) else {
            self.all = true;
            return;
        };
        for item in items {
            let ids: Vec<_> = ["value", "original_value"]
                .iter()
                .filter_map(|field| group_id(&item[*field]).ok())
                .collect();
            self.all |= ids.is_empty();
            self.ids.extend(ids.into_iter().map(str::to_owned));
        }
    }
}

impl GroupInventory {
    pub fn read(show: u64, record: &Value) -> Result<Self> {
        let listing = &record["episode_groups"];
        if listing.is_null() {
            return Ok(Self::default());
        }
        ensure!(
            listing["success"] != false,
            "TMDB episode group listing failed"
        );
        ensure!(
            listing["id"].is_null() || listing["id"].as_u64() == Some(show),
            "TMDB returned groups for a different show"
        );
        let mut signatures = BTreeMap::new();
        for group in array(listing, "results")? {
            let id = group_id(group)?;
            ensure!(
                signatures
                    .insert(id.into(), trakkin_mappings_source::content_hash(group)?)
                    .is_none(),
                "Duplicate TMDB episode group ID"
            );
        }
        Ok(Self(signatures))
    }

    pub fn plan(
        &self,
        request: &AcquisitionRequest,
        changes: &GroupChanges,
        full: bool,
    ) -> Result<(Vec<String>, Vec<String>)> {
        let mut current = Vec::new();
        let mut unlisted = Vec::new();
        let known = request
            .members
            .iter()
            .flatten()
            .map(|key| {
                let id = key
                    .strip_prefix("episode_group:")
                    .context("Invalid TMDB episode group member key")?;
                ensure!(valid_id(id), "Invalid TMDB episode group ID");
                Ok(id)
            })
            .collect::<Result<BTreeSet<_>>>()?;
        for (id, signature) in &self.0 {
            if full
                || changes.all
                || changes.ids.contains(id)
                || !known.contains(id.as_str())
                || request
                    .stored
                    .as_ref()
                    .and_then(|stored| stored["group_signatures"][id].as_str())
                    != Some(signature)
            {
                current.push(format!("episode_group:{id}"));
            }
        }
        for id in known {
            if !self.0.contains_key(id) {
                unlisted.push(format!("episode_group:{id}"));
            }
        }
        Ok((current, unlisted))
    }
}

pub(super) fn confirms_group_owner(record: &Value, show: u64) -> bool {
    let Some(sections) = record["groups"].as_array() else {
        return false;
    };
    let mut found = false;
    for section in sections {
        let Some(episodes) = section["episodes"].as_array() else {
            return false;
        };
        for episode in episodes {
            if episode["show_id"].as_u64() != Some(show) {
                return false;
            }
            found = true;
        }
    }
    found
}

fn group_id(group: &Value) -> Result<&str> {
    let id = group["id"]
        .as_str()
        .context("Missing TMDB episode group ID")?;
    ensure!(valid_id(id), "Invalid TMDB episode group ID");
    Ok(id)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}
