use trakkin_mappings_source::Snapshot;

use crate::*;

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Part {
    Season {
        id: u64,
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
        let verified = self.verify_batch_collisions(root, pieces, &parts)?;
        let mut snapshots = Vec::new();
        let mut routed = Vec::new();
        for (piece, part) in pieces.iter().zip(&parts) {
            match part {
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

        for (piece, part) in pieces.iter().zip(&parts) {
            let Some(Part::Season { id }) = part else {
                continue;
            };
            let key = format!("season:{id}");
            let mut season = piece
                .records
                .iter()
                .find(|snapshot| snapshot.key == key)
                .context("Missing TMDB season snapshot")?
                .clone();
            normalize_season(root, *id, &mut season, &outcomes, retained)?;
            snapshots.push(season);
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
    outcomes: &Outcomes<'_>,
    retained: &mut BTreeSet<String>,
) -> Result<()> {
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
    let mut disputes = Vec::new();
    let mut current = Vec::with_capacity(rows.len());
    for row in rows {
        let listed_id = id(&row, "id")?;
        let number = row["episode_number"]
            .as_u64()
            .context("Missing TMDB listed episode number")?;
        if let Some(&observed) = outcomes.get(&Slot { season_id, number }) {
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
            let member_id = id(detail, "id")?;
            if member_id != listed_id {
                disputes.push(row);
                current.push(json!({"id":member_id,"show_id":show,"season_number":season,"episode_number":number}));
                continue;
            }
        }
        current.push(row);
    }
    payload["episodes"] = json!(current);
    if !disputes.is_empty() {
        payload["episode_listing_disagreements"] = json!(disputes);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::Map;
    use trakkin_mappings_source::TaskDescriptor;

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
            part: Some(json!(Part::Season { id: 10 })),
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
            .assemble_records("tv:1", &pieces, &mut retained)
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
}
