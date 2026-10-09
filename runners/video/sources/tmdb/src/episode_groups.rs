use trakkin_mappings_source::AcquisitionRequest;

use crate::*;

#[derive(Default)]
pub(super) struct GroupInventory(BTreeSet<String>);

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
        let mut ids = BTreeSet::new();
        for group in array(listing, "results")? {
            let id = group_id(group)?;
            ensure!(ids.insert(id.into()), "Duplicate TMDB episode group ID");
        }
        Ok(Self(ids))
    }

    pub fn plan(&self, request: &AcquisitionRequest) -> Result<(Vec<String>, Vec<String>)> {
        let listed = self
            .0
            .iter()
            .map(|id| format!("episode_group:{id}"))
            .collect();
        let mut unlisted = Vec::new();
        for key in request.members.iter().flatten() {
            let id = key
                .strip_prefix("episode_group:")
                .context("Invalid TMDB episode group member key")?;
            ensure!(valid_id(id), "Invalid TMDB episode group ID");
            if !self.0.contains(id) {
                unlisted.push(key.clone());
            }
        }
        Ok((listed, unlisted))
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
