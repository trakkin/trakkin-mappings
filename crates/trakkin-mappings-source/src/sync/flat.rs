use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use super::{
    ActiveRun, BATCH_SIZE, Checkpoint, Observation, Phase, Report, RequestUsage, RunProgress,
    RunSummary, SyncOptions, descriptor, load_checkpoint, persist, saved, select_mode,
};
use crate::{
    Content, Discovered, Discovery, FetchRequest, Mode, Resume, Source, SupplementalOutcome,
    inventory::InventoryDiscoveryRequest,
    storage::{Batch, Commit, Entry, PostgresStore, Record, Update},
};

pub(super) fn sync_flat(
    provider: &mut (impl Source + ?Sized),
    storage: &mut PostgresStore,
    options: SyncOptions,
    now: i64,
    mut progress: impl FnMut(Phase, &Report),
) -> Result<RunSummary> {
    let batch_size = provider.fetch_batch_size().min(BATCH_SIZE);
    ensure!(batch_size > 0, "Source fetch batch size must be positive");
    let refresh_limit = provider.flat_refresh_limit();
    let requests = provider.request_counter();
    let mut report = Report::default();
    progress(Phase::Loading, &report);
    let mut checkpoint: Checkpoint = load_checkpoint(storage)?;
    let mode = select_mode(
        checkpoint.watermark,
        checkpoint.run.as_ref().map(|run| run.mode),
        options,
    )?;
    if let Some(run) = &checkpoint.run
        && (options.restart
            || (provider.resume(run.mode) == Resume::Restart
                && matches!(run.progress, RunProgress::Discover { .. })))
    {
        checkpoint.run = None;
        checkpoint.provider = provider.checkpoint_on_restart(checkpoint.provider);
    }
    let mut active = checkpoint.run.take().unwrap_or_else(|| ActiveRun {
        id: format!(
            "{}-{}-{}",
            provider.source(),
            mode.name(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ),
        mode,
        started_at: now,
        provider: checkpoint.provider.clone(),
        report: Report::default(),
        domains: BTreeSet::new(),
        progress: RunProgress::Discover {
            cursor: Value::Null,
        },
    });
    ensure!(
        !active.id.is_empty() && active.started_at >= 0 && active.started_at <= now,
        "Invalid active run"
    );
    let started = active.started_at;
    report = active.report.clone();
    let mut requests = RequestUsage::new(requests, &report);
    let source = provider.source().to_owned();
    let observation = Observation {
        now,
        started,
        run_id: &active.id,
        mode,
        source: &source,
    };
    let watermark = checkpoint.watermark;
    if let Some(watermark) = watermark {
        ensure!(
            watermark >= 0 && watermark <= started,
            "Invalid synchronization watermark"
        );
    }
    provider.restore(&active.provider)?;
    persist(storage, &checkpoint, Some(&active), &Batch::default(), &[])?;
    loop {
        crate::coordination::check()?;
        let mut sweeping = false;
        let mut refreshing = false;
        let mut consumed = None;
        let changes = match &active.progress {
            RunProgress::Acquire
            | RunProgress::Reconcile { .. }
            | RunProgress::DrainDiscovery { .. } => {
                anyhow::bail!("Unexpected hierarchical acquisition progress for a batch source")
            }
            RunProgress::Discover { cursor } => {
                progress(Phase::Discovering, &report);
                let page = if let Some(discovery) = provider.inventory_discovery() {
                    discovery.discover_inventory(
                        InventoryDiscoveryRequest {
                            mode,
                            watermark,
                            cursor,
                            until: started,
                        },
                        &mut storage.run_inventory(&active.id)?,
                    )
                } else {
                    provider.discover(mode, watermark, cursor, started)
                };
                let page = match page {
                    Ok(page) => page,
                    Err(error) => {
                        requests.update(&mut active.report, "discovery");
                        persist(storage, &checkpoint, Some(&active), &Batch::default(), &[])?;
                        return Err(error);
                    }
                };
                ensure!(
                    page.next.as_ref() != Some(cursor),
                    "Source pagination did not advance"
                );
                ensure!(
                    page.repairs.is_empty(),
                    "Unexpected hierarchical repairs for a batch source"
                );
                let reason = shared_reason(
                    page.changes
                        .iter()
                        .map(|change| change.reason.as_deref().unwrap_or("discovery")),
                );
                requests.update(&mut report, reason);
                report.feed_gaps.extend(page.feed_gap);
                let mut changes: BTreeMap<_, _> = page
                    .changes
                    .into_iter()
                    .map(|change| (change.key.clone(), change))
                    .collect();
                for membership in page.memberships {
                    let mut after = String::new();
                    loop {
                        let previous = storage.children(&membership.parent, &after)?;
                        if previous.is_empty() {
                            break;
                        }
                        for key in previous {
                            after.clone_from(&key);
                            if !membership.members.contains(&key) {
                                changes.entry(key.clone()).or_insert_with(|| Discovered::absent(
                                    key, json!({"reason":"parent_membership_absent","parent":membership.parent}),
                                ));
                            }
                        }
                    }
                }
                active.progress = RunProgress::Batch { next: page.next };
                active.provider = provider.checkpoint();
                active.report = report.clone();
                storage.stage_discovery(
                    &active.id,
                    &saved(&checkpoint, Some(&active)),
                    changes.into_values(),
                )?;
                continue;
            }
            RunProgress::Batch { next } => {
                if let Some((through, batch)) = storage.pending_discovery(&active.id, batch_size)? {
                    consumed = Some((through, batch.len() as u64));
                    batch
                } else {
                    if let Some(cursor) = next {
                        active.progress = RunProgress::Discover {
                            cursor: cursor.clone(),
                        };
                    } else if mode == Mode::Full {
                        ensure!(
                            !active.domains.is_empty(),
                            "Refusing to reconcile an empty catalogue"
                        );
                        for domain in provider.required_catalogue_domains() {
                            ensure!(
                                active.domains.contains(domain),
                                "Refusing to reconcile an empty {domain} catalogue"
                            );
                        }
                        active.progress = RunProgress::Absence {
                            after: String::new(),
                        };
                    } else if refresh_limit > 0 {
                        checkpoint.finish_feed(&mut report, started);
                        active.report = report.clone();
                        active.progress = RunProgress::Refresh {
                            remaining: refresh_limit,
                        };
                    } else {
                        break;
                    }
                    persist(storage, &checkpoint, Some(&active), &Batch::default(), &[])?;
                    continue;
                }
            }
            RunProgress::Refresh { remaining } => {
                ensure!(
                    mode == Mode::Incremental,
                    "Unexpected full-run refresh phase"
                );
                refreshing = true;
                if *remaining == 0 {
                    break;
                }
                let keys = storage.due_records(started, (*remaining).min(batch_size))?;
                if keys.is_empty() {
                    break;
                }
                keys.into_iter().map(Discovered::fetch).collect()
            }
            RunProgress::Absence { after } => {
                sweeping = true;
                let keys = storage.unseen(&active.id, after)?;
                if keys.is_empty() {
                    break;
                }
                keys.into_iter()
                    .take(batch_size)
                    .map(|key| provider.absence(key))
                    .collect()
            }
        };
        let keys: Vec<_> = changes.iter().map(|change| change.key.clone()).collect();
        let entries = storage.entries(&keys)?;
        let mut descriptors = BTreeMap::new();
        let mut fetch = Vec::new();
        let mut reasons = BTreeMap::new();
        let mut skipped = BTreeSet::new();
        for change in &changes {
            let key = &change.key;
            let entry = entries.get(key);
            let mut supplied = descriptor(
                entry
                    .map(|entry| entry.metadata.clone())
                    .unwrap_or_else(|| json!({})),
            );
            if let Some(task) = change.task() {
                supplied
                    .as_object_mut()
                    .context("Source metadata must be an object")?
                    .extend(task.record_metadata().as_object().unwrap().clone());
            }
            match &change.action {
                Discovery::Acquire { .. }
                    if mode == Mode::Full
                        && !sweeping
                        && entry.is_some_and(|entry| {
                            !entry.deleted
                                && entry.seen_run.as_deref() == Some(&active.id)
                                && descriptor(entry.metadata.clone()) == supplied
                        }) =>
                {
                    skipped.insert(key);
                }
                Discovery::ConfirmAbsent { stored_only: true }
                    if entry.is_none_or(|entry| entry.deleted) =>
                {
                    skipped.insert(key);
                }
                Discovery::Acquire { .. } | Discovery::ConfirmAbsent { .. } => {
                    let reason = match &change.action {
                        Discovery::ConfirmAbsent { .. } => {
                            change.reason.as_deref().unwrap_or("confirm_absence")
                        }
                        _ if refreshing => "scheduled_refresh",
                        _ if sweeping => "confirm_absence",
                        _ => change.reason.as_deref().unwrap_or("acquisition"),
                    };
                    reasons.insert(key.clone(), reason);
                    fetch.push(FetchRequest {
                        key: key.clone(),
                        descriptor: supplied.clone(),
                    });
                }
                _ => {}
            }
            descriptors.insert(key, supplied);
        }
        progress(Phase::Fetching, &report);
        let mut fetched = BTreeMap::new();
        for batch in fetch.chunks(batch_size) {
            let reason = shared_reason(batch.iter().map(|request| reasons[&request.key]));
            let records = match provider.fetch(batch) {
                Ok(records) => records,
                Err(error) => {
                    requests.update(&mut active.report, reason);
                    persist(storage, &checkpoint, Some(&active), &Batch::default(), &[])?;
                    return Err(error);
                }
            };
            requests.update(&mut report, reason);
            ensure!(
                records.len() == batch.len(),
                "Source returned incomplete batch"
            );
            report.fetched += batch.len() as u64;
            fetched.extend(
                batch
                    .iter()
                    .zip(records)
                    .map(|(request, record)| (&request.key, record)),
            );
        }
        progress(Phase::Preparing, &report);
        let mut batch = Batch::default();
        let mut refresh = BTreeMap::new();
        let mut seen = Vec::new();
        for change in &changes {
            let key = &change.key;
            if skipped.contains(key) {
                continue;
            }
            let (record, supplied_evidence, deletion) = match &change.action {
                Discovery::Observe { payload } => {
                    report.fetched += 1;
                    (Some(payload), change.record_metadata.as_ref(), Value::Null)
                }
                Discovery::Acquire { .. } | Discovery::ConfirmAbsent { .. } => {
                    let record = fetched
                        .get(key)
                        .context("Missing acquired record")?
                        .as_ref();
                    (
                        record.map(|record| &record.payload),
                        record.and_then(|record| record.metadata.as_ref()),
                        json!({"reason":"not_found"}),
                    )
                }
                Discovery::Absent { evidence } => (None, None, evidence.clone()),
            };
            let entry = entries.get(key);
            let mut supplied = supplied_evidence
                .cloned()
                .or_else(|| record.and_then(|payload| provider.record_metadata(key, payload)))
                .unwrap_or_else(|| descriptors[key].clone());
            let mut supplemental = SupplementalOutcome::None;
            let deadline = record.and_then(|payload| {
                let (policy, outcome) = provider.prepare_record_observation(
                    key,
                    payload,
                    entry.filter(|entry| !entry.deleted),
                    &mut supplied,
                );
                supplemental = outcome;
                report.supplemental_failures +=
                    u64::from(supplemental == SupplementalOutcome::Failed);
                report.supplemental_recoveries +=
                    u64::from(supplemental == SupplementalOutcome::Recovered);
                policy.deadline(key, now)
            });
            if deadline != entry.and_then(|entry| entry.refresh_after) {
                refresh.insert(key.clone(), deadline);
            }
            let content = Content::new(record.unwrap_or(&deletion), record.is_none())?;
            let changed = !entry.is_some_and(|entry| entry.matches(&content));
            let metadata =
                observation.metadata(provider.record_domain(key), &supplied, entry, changed)?;
            let metadata_changed = entry.map(|entry| &entry.metadata) != Some(&metadata);
            let structure_changed = !changed
                && metadata_changed
                && record.zip(entry).is_some_and(|(payload, entry)| {
                    metadata_structure_changed(provider.source(), key, payload, entry, &metadata)
                });
            let observation_changed = changed || structure_changed;
            report.metadata_structure_changes += u64::from(structure_changed);
            report.unchanged += u64::from(!observation_changed);
            if let Some(reason) = &change.reason {
                let count = report
                    .acquisition_reasons
                    .entry(reason.clone())
                    .or_default();
                count.observed += 1;
                count.changed += u64::from(observation_changed);
            }
            if change.verification && mode == Mode::Incremental && observation_changed {
                let availability_only = if supplemental != SupplementalOutcome::None
                    && let Some((payload, entry)) = record.zip(entry.filter(|entry| !entry.deleted))
                    && let Some(previous) = storage.get(key)?
                {
                    provider.same_primary_payload(&previous.payload, payload)
                        && !metadata_structure_changed(
                            provider.source(),
                            key,
                            payload,
                            entry,
                            &metadata,
                        )
                } else {
                    false
                };
                report.verification_availability_changes += u64::from(availability_only);
                report.verification_changes += u64::from(!availability_only);
            }
            if changed || metadata_changed {
                batch.updates.insert(
                    key.clone(),
                    Update {
                        content: changed.then_some(content),
                        metadata,
                    },
                );
            }
            if !refreshing {
                seen.push(key.clone());
                if entry.is_none_or(|entry| entry.seen_run.as_deref() != Some(&active.id)) {
                    report.discovered += 1;
                }
            }
            if !sweeping
                && !refreshing
                && !matches!(
                    change.action,
                    Discovery::ConfirmAbsent { .. } | Discovery::Absent { .. }
                )
                && let Some(domain) = provider.record_domain(key)
            {
                active.domains.insert(domain.into());
            }
        }
        if sweeping {
            active.progress = RunProgress::Absence {
                after: keys.last().unwrap().clone(),
            };
        }
        if let RunProgress::Refresh { remaining } = &mut active.progress {
            *remaining -= keys.len();
        }
        report.changed += batch.content_changes() as u64;
        active.report = report.clone();
        progress(Phase::Committing, &report);
        storage.commit_batch(
            Commit {
                state: &saved(&checkpoint, Some(&active)),
                batch: &batch,
                seen: &seen,
                run_id: &active.id,
            },
            &refresh,
            consumed,
        )?;
        progress(Phase::Committed, &report);
    }
    crate::coordination::check()?;
    report.complete = true;
    checkpoint.finish_feed(&mut report, started);
    checkpoint.watermark = Some(started);
    checkpoint.provider = active.provider;
    let summary = RunSummary {
        id: active.id,
        mode,
        started_at: started,
        completed_at: chrono::Utc::now().timestamp(),
        report,
    };
    checkpoint.last_run = Some(summary.clone());
    persist(storage, &checkpoint, None, &Batch::default(), &[])?;
    progress(Phase::Complete, &summary.report);
    Ok(summary)
}

pub(super) fn shared_reason<'a>(mut reasons: impl Iterator<Item = &'a str>) -> &'a str {
    let first = reasons.next().unwrap_or("discovery");
    if reasons.all(|reason| reason == first) {
        first
    } else {
        "mixed"
    }
}

pub(super) fn metadata_structure_changed(
    source: &str,
    key: &str,
    payload: &Value,
    entry: &Entry,
    metadata: &Value,
) -> bool {
    use crate::projection::structural_fingerprint;
    let mut record = Record {
        key: key.into(),
        revision: 0,
        hash: entry.hash.clone(),
        deleted: false,
        payload: payload.clone(),
        metadata: entry.metadata.clone(),
    };
    let Ok(previous) = structural_fingerprint(source, &record) else {
        return false;
    };
    record.metadata.clone_from(metadata);
    structural_fingerprint(source, &record).is_ok_and(|current| current != previous)
}
