use super::Execution;
use crate::{Snapshot, TaskDescriptor, storage::RootCompletion, sync::*};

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
        let mut completions = Vec::with_capacity(ready.len());
        for completed in &ready {
            let (root, generation) = (&completed.key, completed.generation);
            let pieces = storage.pieces(root, generation)?;
            completions.push(RootCompletion {
                root: root.clone(),
                generation,
            });
            let mut snapshots = pieces
                .iter()
                .flat_map(|piece| &piece.records)
                .map(|snapshot| (snapshot.key.clone(), snapshot.clone()))
                .collect::<BTreeMap<_, _>>();
            if pieces.iter().any(|piece| piece.reconcile) {
                let mut after = String::new();
                loop {
                    let previous = storage.children(root, &after)?;
                    if previous.is_empty() {
                        break;
                    }
                    for key in previous {
                        after = key.clone();
                        snapshots.entry(key.clone()).or_insert_with(|| Snapshot {
                            key,
                            value: None,
                            descriptor: TaskDescriptor {
                                parent: Some(root.clone()),
                                deletion: Some(json!({"reason":"parent_membership_absent"})),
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
                pending.push(snapshot);
            }
        }
        commit_snapshots(provider, storage, checkpoint, active, execution, &pending)?;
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
    snapshots: &[Snapshot],
) -> Result<()> {
    for chunk in snapshots.chunks(BATCH_SIZE) {
        let keys: Vec<_> = chunk.iter().map(|snapshot| snapshot.key.clone()).collect();
        let entries = storage.entries(&keys)?;
        let mut batch = Batch::default();
        let mut unchanged = 0;
        let observation = Observation {
            now: execution.now,
            started: active.started_at,
            run_id: &active.id,
            mode: active.mode,
            source: provider.source(),
        };
        for snapshot in chunk {
            let entry = entries.get(&snapshot.key);
            let deletion = snapshot
                .descriptor
                .deletion
                .clone()
                .unwrap_or_else(|| json!({"reason":"not_found"}));
            let content = Content::new(
                snapshot.value.as_ref().unwrap_or(&deletion),
                snapshot.value.is_none(),
            )?;
            let changed = !entry.is_some_and(|entry| entry.matches(&content));
            unchanged += u64::from(!changed);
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
        execution.notify(storage, &mut saved_run.report, Phase::Committing)?;
        persist(storage, checkpoint, Some(&saved_run), &batch, &keys)?;
        *active = saved_run;
    }
    Ok(())
}
