use super::{Execution, completion::parent_work};
use crate::{
    AcquisitionIntent, Snapshot, TaskDescriptor, VerificationKind, storage::RootCompletion, sync::*,
};

pub(super) fn finalize(
    provider: &(impl Source + ?Sized),
    storage: &mut PostgresStore,
    checkpoint: &Checkpoint,
    active: &mut ActiveRun,
    execution: &mut Execution<'_>,
) -> Result<()> {
    loop {
        let ready = storage.ready_roots()?;
        if ready.is_empty() {
            break;
        }
        let mut pending = Vec::new();
        let mut pending_keys = BTreeSet::new();
        let mut retained_keys = BTreeSet::new();
        let mut related = Vec::new();
        let mut parent_hints = Vec::new();
        let mut moved_links = Vec::new();
        let mut completions = Vec::with_capacity(ready.len());
        let mut current_parents = BTreeMap::new();
        for completed in &ready {
            let (root, generation, verification) =
                (&completed.key, completed.generation, completed.verification);
            let pieces = storage.pieces(root, generation)?;
            completions.push(RootCompletion {
                root: root.clone(),
                generation,
            });
            for piece in &pieces {
                if let Some(hint) = &piece.repair {
                    storage.request_verification(hint, &provider.verification_domains())?;
                }
                let work = provider.related_work(piece, &mut |key| {
                    if !current_parents.contains_key(key) {
                        let record = storage.current_run_record(&active.id, key)?;
                        current_parents.insert(key.to_owned(), record.map(std::sync::Arc::new));
                    }
                    Ok(current_parents[key].clone())
                })?;
                related.extend(work.into_iter().map(|mut request| {
                    if request.descriptor.requirements.intents.is_empty() {
                        request.descriptor.require(AcquisitionIntent::Full);
                    }
                    request.descriptor.trigger.parent_refresh = true;
                    request.descriptor.trigger.verification = verification;
                    request
                }));
                for (child, parent) in &piece.parents {
                    parent_hints.push((child.clone(), parent.clone()));
                    if child == root && provider.parent_domain(child).is_some() {
                        moved_links.push((child.clone(), parent.clone()));
                    }
                }
            }
            let mut retained: BTreeSet<_> = pieces
                .iter()
                .flat_map(|piece| piece.retained.iter().cloned())
                .collect();
            let mut snapshots = BTreeMap::<String, Snapshot>::new();
            for snapshot in provider.assemble_with_saved(
                root,
                &pieces,
                &mut |key| storage.get(key),
                &mut retained,
            )? {
                if let Some(previous) = snapshots.get(&snapshot.key) {
                    if previous.value.is_some() && snapshot.value.is_none() {
                        continue;
                    }
                    if previous.value.is_none() && snapshot.value.is_some() {
                        snapshots.insert(snapshot.key.clone(), snapshot);
                        continue;
                    }
                    ensure!(
                        previous.value == snapshot.value
                            && previous.descriptor == snapshot.descriptor,
                        "Conflicting native records during acquisition of {root}"
                    );
                }
                snapshots.insert(snapshot.key.clone(), snapshot);
            }
            if active.mode == Mode::Full {
                retained_keys.extend(retained.iter().filter(|key| storage.selected(key)).cloned());
            }
            if pieces.iter().any(|piece| piece.reconcile) {
                let mut after = String::new();
                loop {
                    let previous = storage.children(root, &after)?;
                    if previous.is_empty() {
                        break;
                    }
                    for key in previous {
                        after = key.clone();
                        if retained.contains(&key) {
                            continue;
                        }
                        snapshots.entry(key.clone()).or_insert_with(|| Snapshot {
                            key,
                            value: None,
                            descriptor: TaskDescriptor {
                                parent: Some(root.clone()),
                                observation: crate::TaskObservation {
                                    deletion: Some(json!({"reason":"parent_membership_absent"})),
                                    ..Default::default()
                                },
                                ..TaskDescriptor::default()
                            },
                        });
                    }
                }
            }
            for snapshot in snapshots.into_values() {
                if !storage.selected(&snapshot.key) {
                    continue;
                }
                if pending_keys.contains(&snapshot.key) || pending.len() == BATCH_SIZE {
                    commit_snapshots(provider, storage, checkpoint, active, execution, &pending)?;
                    pending.clear();
                    pending_keys.clear();
                }
                pending_keys.insert(snapshot.key.clone());
                pending.push((snapshot, verification));
            }
        }
        let keys: Vec<_> = moved_links.iter().map(|(child, _)| child.clone()).collect();
        let previous = storage.parent_hints(&keys)?;
        for (child, parent) in moved_links {
            if let Some(old) = previous.get(&child).filter(|old| **old != parent) {
                let reason = format!("{child}:{parent}");
                related.push(parent_work(old.clone(), &child, Some(&reason)));
                related.push(parent_work(parent, &child, Some(&reason)));
            }
        }
        if !related.is_empty() {
            storage.capture(&saved(checkpoint, Some(active)), &active.id, &related)?;
        }
        for chunk in parent_hints.chunks(BATCH_SIZE) {
            storage.remember_parent_hints(chunk)?;
        }
        commit_snapshots(provider, storage, checkpoint, active, execution, &pending)?;
        for keys in retained_keys
            .into_iter()
            .collect::<Vec<_>>()
            .chunks(BATCH_SIZE)
        {
            persist(storage, checkpoint, Some(active), &Batch::default(), keys)?;
        }
        storage.complete_roots(&completions)?;
        execution.pending_checked = None;
    }
    Ok(())
}

pub(super) fn commit_snapshots(
    provider: &(impl Source + ?Sized),
    storage: &mut PostgresStore,
    checkpoint: &Checkpoint,
    active: &mut ActiveRun,
    execution: &mut Execution<'_>,
    snapshots: &[(Snapshot, Option<VerificationKind>)],
) -> Result<()> {
    for chunk in snapshots.chunks(BATCH_SIZE) {
        let keys: Vec<_> = chunk
            .iter()
            .map(|(snapshot, _)| snapshot.key.clone())
            .collect();
        let entries = storage.entries(&keys)?;
        let mut batch = Batch::default();
        let mut unchanged = 0;
        let mut repair_changes = 0;
        let observation = Observation {
            now: execution.now,
            started: active.started_at,
            run_id: &active.id,
            mode: active.mode,
            source: provider.source(),
        };
        for (snapshot, kind) in chunk {
            let entry = entries.get(&snapshot.key);
            if snapshot.descriptor.binding.require_current_parent {
                let parent = snapshot
                    .descriptor
                    .parent
                    .as_deref()
                    .context("Missing required snapshot parent")?;
                ensure!(
                    snapshot.value.is_some(),
                    "A parent-guarded snapshot must be live"
                );
                if entry.is_none_or(|entry| {
                    entry.deleted || entry.metadata["parent"].as_str() != Some(parent)
                }) {
                    continue;
                }
            }
            if snapshot.value.is_none()
                && let Some(parent) = snapshot.descriptor.parent.as_deref()
                && entry
                    .and_then(|entry| entry.metadata["parent"].as_str())
                    .is_some_and(|current| current != parent)
            {
                continue;
            }
            let deletion = snapshot
                .descriptor
                .observation
                .deletion
                .clone()
                .unwrap_or_else(|| json!({"reason":"not_found"}));
            let content = Content::new(
                snapshot.value.as_ref().unwrap_or(&deletion),
                snapshot.value.is_none(),
            )?;
            let changed = !entry.is_some_and(|entry| entry.matches(&content));
            unchanged += u64::from(!changed);
            if changed && active.mode == Mode::Incremental && kind.is_some() {
                repair_changes += 1;
            }
            let mut supplied = snapshot.descriptor.record_metadata();
            if snapshot.value.is_none()
                && let Some(entry) = entry
            {
                let mut retained = descriptor(entry.metadata.clone());
                if let Some(fields) = supplied.as_object() {
                    for (name, value) in fields {
                        retained[name] = value.clone();
                    }
                }
                supplied = retained;
            }
            let metadata = observation.metadata(
                provider.record_domain(&snapshot.key),
                &supplied,
                entry,
                changed,
            )?;
            if changed || entry.is_none_or(|entry| entry.metadata != metadata) {
                batch.updates.insert(
                    snapshot.key.clone(),
                    Update {
                        content: changed.then_some(content),
                        metadata,
                    },
                );
            }
        }
        let mut saved_run = active.clone();
        saved_run.report.unchanged += unchanged;
        let changes = batch.content_changes() as u64;
        saved_run.report.changed += changes;
        saved_run.report.repair_changes += repair_changes;
        execution.notify(storage, &mut saved_run.report, Phase::Committing)?;
        persist(storage, checkpoint, Some(&saved_run), &batch, &keys)?;
        *active = saved_run;
    }
    Ok(())
}
