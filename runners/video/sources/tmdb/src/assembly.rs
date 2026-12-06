use serde_json::Map;
use trakkin_mappings_source::{Snapshot, TaskDescriptor};

use crate::{
    season_refresh::{EPISODE_LISTING, EpisodeListing, complete_external_ids},
    *,
};

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Part {
    ScopedShow,
    Season {
        id: u64,
        members: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
        reused: BTreeSet<u64>,
    },
    Episode {
        season_id: u64,
        number: u64,
        key: String,
    },
    EpisodeBatch {
        season_id: u64,
        episodes: Vec<(u64, String)>,
    },
    VerifiedEpisode {
        season_id: u64,
    },
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
struct Slot {
    season_id: u64,
    number: u64,
}

type Outcomes<'a> = BTreeMap<Slot, EpisodeOutcome<'a>>;

#[derive(Clone, Copy, PartialEq)]
enum EpisodeOutcome<'a> {
    Live(&'a Value),
    Absent,
    Conflict,
}

impl Tmdb {
    pub(super) fn assemble_records(
        &self,
        root: &str,
        pieces: &[Acquired],
        saved: &mut dyn FnMut(&str) -> Result<Option<Record>>,
        retained: &mut BTreeSet<String>,
    ) -> Result<Vec<Snapshot>> {
        let parts = pieces
            .iter()
            .map(|piece| {
                piece
                    .part
                    .as_ref()
                    .map(|part| Part::deserialize(part).context("Invalid TMDB acquisition part"))
                    .transpose()
            })
            .collect::<Result<Vec<_>>>()?;
        if pieces.iter().flat_map(|piece| &piece.related).any(|work| {
            work.root == root
                && work.descriptor.trigger.parent_move.is_some()
                && work.descriptor.requires_full()
        }) {
            return Ok(Vec::new());
        }
        let refreshed: BTreeSet<_> = parts
            .iter()
            .filter_map(|part| match part {
                Some(Part::Season { id, .. }) => Some(*id),
                _ => None,
            })
            .collect();
        let verified = self.verify_batch_collisions(root, pieces, &parts)?;
        let mut snapshots = Vec::new();
        let mut routed = Vec::new();
        for (piece, part) in pieces.iter().zip(&parts) {
            match part {
                Some(Part::VerifiedEpisode { season_id }) if refreshed.contains(season_id) => {
                    continue;
                }
                Some(Part::Season { .. }) => continue,
                Some(Part::Episode {
                    season_id,
                    number,
                    key,
                }) => {
                    let slot = Slot {
                        season_id: *season_id,
                        number: *number,
                    };
                    routed.push((slot, episode_snapshot(piece, key)?));
                    continue;
                }
                Some(Part::EpisodeBatch {
                    season_id,
                    episodes,
                }) => {
                    ensure!(
                        episodes.len() == piece.records.len(),
                        "Unexpected batched TMDB episode records"
                    );
                    for (number, key) in episodes {
                        let slot = Slot {
                            season_id: *season_id,
                            number: *number,
                        };
                        let snapshot = if let Some(verified) = verified.get(&slot) {
                            verified
                        } else {
                            episode_snapshot(piece, key)?
                        };
                        routed.push((slot, snapshot));
                    }
                    continue;
                }
                _ => {}
            }
            snapshots.extend(piece.records.iter().cloned());
        }

        let conflicts = conflicting_routes(&routed);
        if !conflicts.is_empty() {
            eprintln!(
                "Warning: TMDB {root} has conflicting placements for {conflicts:?}; leaving them out"
            );
            retained.extend(conflicts.iter().map(|key| (*key).clone()));
        }
        let mut outcomes = Outcomes::new();
        for (slot, snapshot) in routed {
            if conflicts.contains(&snapshot.key) {
                note_outcome(&mut outcomes, slot, EpisodeOutcome::Conflict)?;
            } else {
                let observed = snapshot
                    .value
                    .as_ref()
                    .map_or(EpisodeOutcome::Absent, EpisodeOutcome::Live);
                note_outcome(&mut outcomes, slot, observed)?;
                snapshots.push(snapshot.clone());
            }
        }

        let mut previous_members = BTreeMap::new();
        let mut live = BTreeSet::new();
        for (piece, part) in pieces.iter().zip(&parts) {
            let Some(Part::Season {
                id,
                members,
                reused,
            }) = part
            else {
                continue;
            };
            let key = format!("season:{id}");
            let mut season = piece
                .records
                .iter()
                .find(|snapshot| snapshot.key == key)
                .context("Missing TMDB season snapshot")?
                .clone();
            live.extend(normalize_season(
                root,
                *id,
                &mut season,
                reused,
                &outcomes,
                saved,
                retained,
            )?);
            for key in members.iter().flatten() {
                previous_members.insert(key.clone(), *id);
            }
            snapshots.push(season);
        }
        let emitted: BTreeSet<_> = snapshots
            .iter()
            .map(|snapshot| snapshot.key.clone())
            .collect();
        for (key, season) in previous_members {
            if !live.contains(&key) && !emitted.contains(&key) && !retained.contains(&key) {
                snapshots.push(Snapshot {
                    key,
                    value: None,
                    descriptor: TaskDescriptor {
                        parent: Some(root.into()),
                        metadata: Map::from_iter([("season_id".into(), json!(season))]),
                        observation: trakkin_mappings_source::TaskObservation {
                            deletion: Some(json!({"reason":"season_membership_absent"})),
                            ..Default::default()
                        },
                        ..TaskDescriptor::default()
                    },
                });
            }
        }
        Ok(snapshots)
    }

    fn verify_batch_collisions(
        &self,
        root: &str,
        pieces: &[Acquired],
        parts: &[Option<Part>],
    ) -> Result<BTreeMap<Slot, Snapshot>> {
        let batched: BTreeSet<_> = parts
            .iter()
            .filter_map(|part| match part {
                Some(Part::EpisodeBatch { episodes, .. }) => {
                    Some(episodes.iter().map(|(_, key)| key))
                }
                _ => None,
            })
            .flatten()
            .collect();
        if batched.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut seen = BTreeSet::new();
        let mut conflicts = BTreeSet::new();
        for snapshot in pieces.iter().flat_map(|piece| &piece.records) {
            if batched.contains(&snapshot.key) && !seen.insert(&snapshot.key) {
                conflicts.insert(&snapshot.key);
            }
        }
        let mut verified = BTreeMap::new();
        let show = root
            .strip_prefix("tv:")
            .context("Invalid TMDB episode batch show")?;
        for (piece, part) in pieces.iter().zip(parts) {
            let Some(Part::EpisodeBatch {
                season_id,
                episodes,
            }) = part
            else {
                continue;
            };
            for (number, key) in episodes.iter().filter(|(_, key)| conflicts.contains(key)) {
                let mut snapshot = piece
                    .records
                    .iter()
                    .find(|snapshot| &snapshot.key == key)
                    .context("Missing conflicting TMDB episode record")?
                    .clone();
                let address = snapshot
                    .descriptor
                    .metadata
                    .get("address")
                    .and_then(Value::as_str)
                    .context("Missing conflicting TMDB episode route")?;
                ensure!(
                    address.starts_with(&format!("episode:{show}/"))
                        && address.ends_with(&format!("/{number}")),
                    "Invalid conflicting TMDB episode route"
                );
                snapshot.value = fetch_address(&self.http, &self.token, &self.endpoint, address)?;
                if let Some(record) = &snapshot.value {
                    snapshot.key = format!("episode:{}", id(record, "id")?);
                }
                verified.insert(
                    Slot {
                        season_id: *season_id,
                        number: *number,
                    },
                    snapshot,
                );
            }
        }
        Ok(verified)
    }
}

fn reusable_episode(episode: &Value, show: u64, season: u64, id: u64, number: u64) -> bool {
    complete_external_ids(episode)
        && episode["id"].as_u64() == Some(id)
        && episode["episode_number"].as_u64() == Some(number)
        && episode["season_number"].as_u64() == Some(season)
        && (episode["show_id"].is_null() || episode["show_id"].as_u64() == Some(show))
}

fn episode_snapshot<'a>(piece: &'a Acquired, key: &str) -> Result<&'a Snapshot> {
    piece
        .records
        .iter()
        .find(|snapshot| snapshot.key == key)
        .context("Missing TMDB episode outcome")
}

fn conflicting_routes<'a>(routed: &[(Slot, &'a Snapshot)]) -> BTreeSet<&'a String> {
    let mut placements = BTreeMap::new();
    let mut conflicts = BTreeSet::new();
    for &(slot, snapshot) in routed {
        if snapshot.value.is_some()
            && placements
                .insert(&snapshot.key, slot)
                .is_some_and(|previous| previous != slot)
        {
            conflicts.insert(&snapshot.key);
        }
    }
    conflicts
}

fn note_outcome<'a>(
    outcomes: &mut Outcomes<'a>,
    slot: Slot,
    observed: EpisodeOutcome<'a>,
) -> Result<()> {
    if let Some(previous) = outcomes.insert(slot, observed) {
        ensure!(previous == observed, "Conflicting TMDB episode outcomes");
    }
    Ok(())
}

fn normalize_season(
    root: &str,
    season_id: u64,
    snapshot: &mut Snapshot,
    reused: &BTreeSet<u64>,
    outcomes: &Outcomes<'_>,
    saved: &mut dyn FnMut(&str) -> Result<Option<Record>>,
    retained: &mut BTreeSet<String>,
) -> Result<BTreeSet<String>> {
    let show: u64 = root
        .strip_prefix("tv:")
        .context("Invalid TMDB season parent")?
        .parse()?;
    let payload = snapshot
        .value
        .as_mut()
        .context("Missing TMDB season payload")?;
    ensure!(id(payload, "id")? == season_id, "Wrong TMDB season outcome");
    let season = payload["season_number"]
        .as_u64()
        .context("Missing TMDB listed season number")?;
    let rows = std::mem::take(
        payload["episodes"]
            .as_array_mut()
            .context("TMDB season outcome lacks episodes")?,
    );
    let listing = EpisodeListing::read(show, season, &rows)?;
    let previous = if reused.is_empty() {
        None
    } else {
        let record = saved(&snapshot.key)?.context("Missing TMDB season proof for reuse")?;
        ensure!(
            !record.deleted && record.metadata["parent"].as_str() == Some(root),
            "Saved TMDB season no longer belongs to this show"
        );
        Some(record.metadata)
    };
    let mut signatures = Map::new();
    let mut members = BTreeSet::new();
    let mut disputes = Vec::new();
    let mut current = Vec::with_capacity(rows.len());
    let mut applied = 0;
    for row in rows {
        let listed_id = id(&row, "id")?;
        let number = row["episode_number"]
            .as_u64()
            .context("Missing TMDB listed episode number")?;
        let signature = listing
            .as_ref()
            .and_then(|listing| listing.signature(listed_id, number));
        let observed = outcomes.get(&Slot { season_id, number });
        let mut member_id = listed_id;
        if reused.contains(&listed_id) {
            ensure!(observed.is_none(), "TMDB episode both acquired and reused");
            let expected = previous
                .as_ref()
                .and_then(|metadata| metadata[EPISODE_LISTING][listed_id.to_string()].as_str());
            ensure!(
                signature.is_some() && expected == signature,
                "Saved TMDB episode listing proof changed"
            );
            applied += 1;
            signatures.insert(listed_id.to_string(), json!(signature));
        } else if let Some(&observed) = observed {
            let detail = match observed {
                EpisodeOutcome::Live(detail) => detail,
                EpisodeOutcome::Absent | EpisodeOutcome::Conflict => {
                    if observed == EpisodeOutcome::Conflict {
                        retained.insert(format!("episode:{listed_id}"));
                    }
                    disputes.push(row);
                    continue;
                }
            };
            member_id = id(detail, "id")?;
            if member_id != listed_id {
                disputes.push(row);
                current.push(json!({"id":member_id,"show_id":show,"season_number":season,"episode_number":number}));
                members.insert(format!("episode:{member_id}"));
                continue;
            }
            if let Some(signature) =
                signature.filter(|_| reusable_episode(detail, show, season, listed_id, number))
            {
                signatures.insert(listed_id.to_string(), json!(signature));
            }
        }
        members.insert(format!("episode:{member_id}"));
        current.push(row);
    }
    ensure!(applied == reused.len(), "Missing TMDB episode reuse slots");
    payload["episodes"] = json!(current);
    if !disputes.is_empty() {
        payload["episode_listing_disagreements"] = json!(disputes);
    }
    if !signatures.is_empty() {
        snapshot
            .descriptor
            .metadata
            .insert(EPISODE_LISTING.into(), Value::Object(signatures));
    }
    Ok(members)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflicting_episode_placements_are_omitted_without_deleting_the_record() {
        let provider = Tmdb::new("fixture".into(), Tmdb::TELEVISION).unwrap();
        let mut pieces = vec![Acquired {
            records: vec![Snapshot {
                key: "season:10".into(),
                value: Some(json!({"id":10,"season_number":1,"episodes":[
                    {"id":100,"season_number":1,"episode_number":1},
                    {"id":101,"season_number":1,"episode_number":2},
                    {"id":102,"season_number":1,"episode_number":3}
                ]})),
                descriptor: TaskDescriptor::default(),
            }],
            part: Some(json!(Part::Season {
                id: 10,
                members: Some(vec!["episode:100".into(), "episode:102".into()]),
                reused: BTreeSet::new(),
            })),
            ..Acquired::default()
        }];
        for (number, id) in [(1, 102), (2, 101), (3, 102)] {
            let key = format!("episode:{id}");
            pieces.push(Acquired {
                records: vec![Snapshot {
                    key: key.clone(),
                    value: Some(json!({"id":id,"season_number":1,"episode_number":number})),
                    descriptor: TaskDescriptor {
                        metadata: Map::from_iter([(
                            "address".into(),
                            json!(format!("episode:1/1/{number}")),
                        )]),
                        parent: Some("tv:1".into()),
                        ..TaskDescriptor::default()
                    },
                }],
                part: Some(json!(Part::Episode {
                    season_id: 10,
                    number,
                    key
                })),
                ..Acquired::default()
            });
        }
        let mut retained = BTreeSet::new();
        let snapshots = provider
            .assemble_records("tv:1", &pieces, &mut |_| Ok(None), &mut retained)
            .unwrap();
        assert_eq!(
            retained,
            BTreeSet::from(["episode:100".into(), "episode:102".into()])
        );
        assert_eq!(snapshots.len(), 2);
        assert_eq!(snapshots[0].key, "episode:101");
        let season = snapshots[1].value.as_ref().unwrap();
        assert_eq!(
            season["episodes"],
            json!([{"id":101,"season_number":1,"episode_number":2}])
        );
        assert_eq!(
            season["episode_listing_disagreements"],
            json!([
                {"id":100,"season_number":1,"episode_number":1},
                {"id":102,"season_number":1,"episode_number":3}
            ])
        );
    }

    #[test]
    fn selective_season_refresh_reconciles_only_its_prior_members() {
        let provider = Tmdb::new("fixture".into(), Tmdb::TELEVISION).unwrap();
        let pieces = vec![
            Acquired {
                records: vec![Snapshot {
                    key: "season:10".into(),
                    value: Some(json!({"id":10,"season_number":1,"episodes":[
                        {"id":100,"season_number":1,"episode_number":1},
                        {"id":102,"season_number":1,"episode_number":2}
                    ]})),
                    descriptor: TaskDescriptor {
                        parent: Some("tv:1".into()),
                        metadata: Map::from_iter([("season_id".into(), json!(10))]),
                        ..TaskDescriptor::default()
                    },
                }],
                part: Some(json!(Part::Season {
                    id: 10,
                    members: Some(vec![
                        "episode:100".into(),
                        "episode:102".into(),
                        "episode:103".into(),
                    ]),
                    reused: BTreeSet::new(),
                })),
                ..Acquired::default()
            },
            Acquired {
                records: vec![Snapshot {
                    key: "episode:101".into(),
                    value: Some(json!({"id":101,"season_number":1,"episode_number":1})),
                    descriptor: TaskDescriptor {
                        parent: Some("tv:1".into()),
                        metadata: Map::from_iter([("season_id".into(), json!(10))]),
                        ..TaskDescriptor::default()
                    },
                }],
                part: Some(json!(Part::Episode {
                    season_id: 10,
                    number: 1,
                    key: "episode:101".into(),
                })),
                ..Acquired::default()
            },
            Acquired {
                records: vec![Snapshot {
                    key: "episode:100".into(),
                    value: Some(json!({"id":100,"season_number":2,"episode_number":1})),
                    descriptor: TaskDescriptor {
                        parent: Some("tv:1".into()),
                        metadata: Map::from_iter([("season_id".into(), json!(20))]),
                        ..TaskDescriptor::default()
                    },
                }],
                ..Acquired::default()
            },
        ];
        let snapshots = provider
            .assemble_records("tv:1", &pieces, &mut |_| Ok(None), &mut BTreeSet::new())
            .unwrap();
        let season = snapshots
            .iter()
            .find(|record| record.key == "season:10")
            .unwrap();
        let value = season.value.as_ref().unwrap();
        assert_eq!(value["episodes"][0]["id"], 101);
        assert_eq!(value["episode_listing_disagreements"][0]["id"], 100);
        assert_eq!(season.value.as_ref().unwrap()["episodes"][1]["id"], 102);
        assert!(
            snapshots
                .iter()
                .any(|record| record.key == "episode:100" && record.value.is_some())
        );
        assert!(
            snapshots
                .iter()
                .any(|record| record.key == "episode:103" && record.value.is_none())
        );
        assert_eq!(snapshots.len(), 4);
    }
}
