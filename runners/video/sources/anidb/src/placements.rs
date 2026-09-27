use std::collections::{BTreeMap, HashMap, hash_map::Entry};

use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use serde_json::{Value, json};
use trakkin_mappings_source::inventory::InventoryEntry;

use crate::anime::Anime;

const MAX_EPISODES: usize = 1_000_000;

#[derive(Clone, Copy)]
struct Placement {
    anime_id: u64,
    prefix: &'static str,
    number: u64,
    update: Option<NaiveDate>,
}

#[derive(Default)]
pub(super) struct Placements {
    first: HashMap<u64, Placement>,
    duplicates: BTreeMap<u64, Vec<Placement>>,
    total: usize,
}

struct Conflict {
    winner: Option<u64>,
    evidence: Value,
}

pub(super) struct Conflicts(BTreeMap<u64, Conflict>);

impl Placement {
    fn evidence(&self) -> Value {
        json!({
            "anime_id": self.anime_id,
            "epno": format!("{}{}", self.prefix, self.number),
            "update": self.update.map(|date| date.to_string()),
        })
    }
}

impl Placements {
    pub fn observe(&mut self, anime: &Anime<'_>) -> Result<()> {
        self.total += anime.episodes.len() + anime.extras.len();
        ensure!(
            self.total <= MAX_EPISODES,
            "Too many AniDB episode placements"
        );
        for episode in anime.episodes.iter().chain(&anime.extras) {
            let placement = Placement {
                anime_id: anime.id,
                prefix: episode.kind.prefix,
                number: episode.number,
                update: episode.update.and_then(|date| date.parse().ok()),
            };
            match self.first.entry(episode.id) {
                Entry::Vacant(entry) => {
                    entry.insert(placement);
                }
                Entry::Occupied(entry) => {
                    self.duplicates
                        .entry(episode.id)
                        .or_insert_with(|| vec![*entry.get()])
                        .push(placement);
                }
            }
        }
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.first.len()
    }

    pub fn resolve(self) -> Conflicts {
        let mut conflicts = BTreeMap::new();
        for (id, mut placements) in self.duplicates {
            placements.sort_unstable_by_key(|row| row.anime_id);
            let winner = newest_parent(&placements);
            let evidence = Value::Array(placements.iter().map(Placement::evidence).collect());
            if winner.is_none() {
                eprintln!("Warning: unresolved AniDB episode {id} placements: {evidence}");
            }
            conflicts.insert(id, Conflict { winner, evidence });
        }
        Conflicts(conflicts)
    }
}

fn newest_parent(placements: &[Placement]) -> Option<u64> {
    let newest = placements.iter().max_by_key(|row| row.update)?;
    let latest = newest.update?;
    for row in placements {
        if row.anime_id != newest.anime_id && row.update? == latest {
            return None;
        }
    }
    Some(newest.anime_id)
}

impl Conflicts {
    pub fn unresolved(&self) -> impl Iterator<Item = InventoryEntry> {
        self.0
            .iter()
            .filter(|(_, conflict)| conflict.winner.is_none())
            .map(|(&id, conflict)| {
                entry(
                    "episode",
                    id,
                    json!({"id": id, "status": "unresolved", "placements": conflict.evidence}),
                )
            })
    }

    pub fn records(&self, mut anime: Value) -> Result<Vec<InventoryEntry>> {
        let anime_id = anime["id"].as_u64().context("Missing staged anime ID")?;
        let mut records = Vec::new();
        for field in ["episodes", "extras"] {
            let episodes = anime[field]
                .as_array_mut()
                .context("Missing staged episode list")?;
            for episode in episodes.iter_mut() {
                let id = episode["id"]
                    .as_u64()
                    .context("Missing staged episode ID")?;
                let conflict = self.0.get(&id);
                if conflict.is_some_and(|row| row.winner != Some(anime_id)) {
                    *episode = Value::Null;
                    continue;
                }
                let mut payload = episode.clone();
                payload["anime_id"] = json!(anime_id);
                if let Some(conflict) = conflict {
                    payload["placements"] = conflict.evidence.clone();
                }
                records.push(entry("episode", id, payload));
            }
            episodes.retain(|row| !row.is_null());
        }
        records.push(entry("anime", anime_id, anime));
        Ok(records)
    }
}

fn entry(domain: &str, id: u64, payload: Value) -> InventoryEntry {
    InventoryEntry {
        key: format!("{domain}:{id}"),
        inline_payload: Some(payload),
        reason: None,
    }
}
