mod completion;
mod finish;
mod pipeline;

use std::time::{Duration, Instant};

use self::completion::{parent_work, task_metadata};
use super::*;
use crate::{AcquisitionIntent, TaskDescriptor, VerificationKind, WorkRequest, storage::Task};

const VERIFICATION_WINDOW: usize = 64;

struct Execution<'a> {
    now: i64,
    requests: RequestUsage,
    request_reason: &'static str,
    progress: &'a mut dyn FnMut(Phase, &Report),
    pending_checked: Option<Instant>,
    pending_work: u64,
}

impl Execution<'_> {
    fn notify(
        &mut self,
        storage: &mut PostgresStore,
        report: &mut Report,
        phase: Phase,
    ) -> Result<()> {
        crate::coordination::check()?;
        self.requests.update(report, self.request_reason);
        if self
            .pending_checked
            .is_none_or(|checked| checked.elapsed() >= Duration::from_millis(250))
            || matches!(phase, Phase::Committed | Phase::Complete)
        {
            self.pending_work = storage.pending_work()?;
            self.pending_checked = Some(Instant::now());
        }
        report.pending_work = self.pending_work;
        (self.progress)(phase, report);
        Ok(())
    }
}

pub(super) fn sync(
    provider: &mut (impl Source + ?Sized),
    storage: &mut PostgresStore,
    options: SyncOptions,
    now: i64,
    mut progress: impl FnMut(Phase, &Report),
) -> Result<RunSummary> {
    let mut checkpoint = load_checkpoint(storage)?;
    let watermark = if options.restart
        && checkpoint
            .run
            .as_ref()
            .is_some_and(|run| run.mode == Mode::Incremental)
    {
        checkpoint.last_run.as_ref().map(|run| run.started_at)
    } else {
        checkpoint.watermark
    };
    let expired = provider.max_incremental_age().is_some_and(|age| {
        watermark.is_some_and(|watermark| now.saturating_sub(watermark) >= age)
            && (options.restart
                || checkpoint
                    .run
                    .as_ref()
                    .is_none_or(|run| run.mode != Mode::Full))
    });
    let options = if expired {
        SyncOptions {
            full: true,
            restart: true,
        }
    } else {
        options
    };
    if expired {
        eprintln!(
            "{} change-feed baseline expired; rebuilding the full catalogue",
            provider.source()
        );
    }
    if options.restart {
        if checkpoint
            .run
            .as_ref()
            .is_some_and(|run| run.mode == Mode::Incremental)
        {
            checkpoint.watermark = checkpoint.last_run.as_ref().map(|run| run.started_at);
            checkpoint.captured_through = checkpoint.watermark;
        }
        checkpoint.run = None;
    }
    storage.retry_errors()?;
    let mode = select_mode(
        checkpoint.watermark,
        checkpoint.run.as_ref().map(|run| run.mode),
        options,
    )?;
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
        active.started_at >= 0 && active.started_at <= now,
        "Invalid active run"
    );
    ensure!(
        checkpoint
            .watermark
            .is_none_or(|watermark| watermark >= 0 && watermark <= active.started_at),
        "Invalid synchronization watermark"
    );
    let requests = provider.request_counter();
    let mut execution = Execution {
        now,
        requests: RequestUsage::new(requests, &active.report),
        request_reason: "acquisition",
        progress: &mut progress,
        pending_checked: None,
        pending_work: 0,
    };
    provider.restore(&active.provider)?;
    if options.restart {
        storage.reset_pending(&saved(&checkpoint, Some(&active)))?;
    } else {
        persist(storage, &checkpoint, Some(&active), &Batch::default(), &[])?;
    }
    let result = (|| -> Result<()> {
        if matches!(active.progress, RunProgress::Reconcile { .. }) {
            drain(
                provider,
                storage,
                &checkpoint,
                &mut active,
                None,
                &mut execution,
            )?;
        }
        loop {
            for _ in 0..32 {
                let (cursor, reconciling) = match &active.progress {
                    RunProgress::Discover { cursor } => (cursor, false),
                    RunProgress::Reconcile { cursor } => (cursor, true),
                    _ => break,
                };
                if storage.pending_work()? >= 10_000 {
                    break;
                }
                execution.notify(storage, &mut active.report, Phase::Discovering)?;
                let inventory = if reconciling || mode == Mode::Full {
                    provider.inventory_discovery()
                } else {
                    None
                };
                execution.request_reason = if inventory.is_some() {
                    "inventory"
                } else {
                    "change_feed"
                };
                let page = if let Some(inventory) = inventory {
                    inventory.discover_inventory(
                        InventoryDiscoveryRequest {
                            mode,
                            watermark: checkpoint.watermark,
                            cursor,
                            until: active.started_at,
                        },
                        &mut storage.run_inventory(&active.id)?,
                    )?
                } else {
                    ensure!(
                        !reconciling,
                        "Source does not implement inventory reconciliation"
                    );
                    provider.discover(mode, checkpoint.watermark, cursor, active.started_at)?
                };
                ensure!(
                    page.next.as_ref() != Some(cursor),
                    "Source pagination did not advance"
                );
                ensure!(
                    page.memberships.is_empty(),
                    "Unexpected batch membership for hierarchical acquisition"
                );
                let changes: Vec<_> = page
                    .changes
                    .into_iter()
                    .map(|change| (change.key().to_owned(), change))
                    .collect::<BTreeMap<_, _>>()
                    .into_values()
                    .collect();
                let mut discovered_domains = active.domains.clone();
                let mut work = Vec::new();
                let mut parent_hints = Vec::new();
                for chunk in changes.chunks(BATCH_SIZE) {
                    let keys: Vec<_> = chunk.iter().map(|change| change.key().to_owned()).collect();
                    let mut contexts = storage.acquisition_contexts(&keys)?;
                    for change in chunk {
                        let key = change.key();
                        let context = contexts.remove(key).unwrap_or_default();
                        let mut supplied = task_metadata(context.metadata);
                        let mut fresh = match &change.action {
                            Discovery::Acquire { task } => task.as_ref().clone(),
                            Discovery::Absent { evidence } => TaskDescriptor {
                                observation: crate::TaskObservation {
                                    deletion: Some(evidence.clone()),
                                    ..Default::default()
                                },
                                ..TaskDescriptor::default()
                            },
                            Discovery::ConfirmAbsent { .. } => TaskDescriptor::default(),
                            Discovery::Observe { .. } => anyhow::bail!(
                                "Unexpected inline observation for hierarchical acquisition"
                            ),
                        };
                        let tracks_parent = provider.parent_domain(key).is_some();
                        let mut old_parents = BTreeSet::new();
                        if tracks_parent {
                            old_parents.extend(
                                supplied.parent.iter().chain(&context.parent_hint).cloned(),
                            );
                            supplied.binding.previous_parents = Some(old_parents.clone());
                            supplied.parent = supplied.parent.or(context.parent_hint);
                        }
                        if matches!(change.action, Discovery::ConfirmAbsent { .. }) {
                            fresh.require(AcquisitionIntent::Full);
                        }
                        let absent = fresh.observation.deletion.is_some();
                        supplied.apply_observation(&fresh);
                        if mode == Mode::Full {
                            supplied.require(AcquisitionIntent::Full);
                        } else if supplied.requirements.intents.is_empty() {
                            supplied.require(AcquisitionIntent::Metadata);
                        }
                        if tracks_parent && let Some(parent) = &supplied.parent {
                            old_parents.remove(parent);
                            let defer_parent =
                                storage.selected(key) && provider.defer_parent(change, mode);
                            if !defer_parent {
                                let reason =
                                    (!old_parents.is_empty()).then(|| format!("{key}:{parent}"));
                                if fresh.parent.is_some() || absent {
                                    for target in std::iter::once(parent.clone()).chain(old_parents)
                                    {
                                        let mut request =
                                            parent_work(target, key, reason.as_deref());
                                        request.descriptor.observation.observed_at =
                                            supplied.observation.observed_at;
                                        work.push(request);
                                    }
                                }
                                if let Some(parent) = &fresh.parent {
                                    parent_hints.push((key.to_owned(), parent.clone()));
                                }
                            }
                            if !storage.selected(key) && (fresh.parent.is_some() || absent) {
                                continue;
                            }
                        } else if tracks_parent {
                            supplied.binding.resolve_parent = true;
                        }
                        discovered_domains.insert(
                            provider
                                .record_domain(key)
                                .context(
                                    "Source did not identify the domain of an acquisition key",
                                )?
                                .into(),
                        );
                        work.push(WorkRequest {
                            root: key.into(),
                            descriptor: supplied,
                        });
                    }
                }
                let mut next_active = active.clone();
                next_active.domains = discovered_domains;
                let mut next_checkpoint = checkpoint.clone();
                next_active.report.discovered += work.len() as u64;
                next_active.report.feed_gaps.extend(page.feed_gap);
                next_active.provider = provider.checkpoint();
                next_active.progress = match page.next {
                    Some(cursor) if reconciling => RunProgress::Reconcile { cursor },
                    Some(cursor) if page.drain_before_next => {
                        RunProgress::DrainDiscovery { cursor }
                    }
                    Some(cursor) => RunProgress::Discover { cursor },
                    None if reconciling => RunProgress::Acquire,
                    None => {
                        next_checkpoint
                            .finish_feed(&mut next_active.report, next_active.started_at);
                        if mode == Mode::Incremental {
                            next_checkpoint.watermark = Some(next_active.started_at);
                        }
                        if mode == Mode::Incremental
                            && checkpoint.watermark.is_some_and(|watermark| {
                                provider.reconcile_inventory_due(watermark, next_active.started_at)
                            })
                        {
                            RunProgress::Reconcile {
                                cursor: Value::Null,
                            }
                        } else {
                            RunProgress::Acquire
                        }
                    }
                };
                execution.notify(storage, &mut next_active.report, Phase::Preparing)?;
                let state = saved(&next_checkpoint, Some(&next_active));
                storage.capture_page(
                    &state,
                    &next_active.id,
                    &work,
                    &page.repairs,
                    &provider.verification_domains(),
                    &parent_hints,
                )?;
                active = next_active;
                checkpoint = next_checkpoint;
                execution.pending_checked = None;
                if !reconciling && matches!(active.progress, RunProgress::Reconcile { .. }) {
                    break;
                }
            }
            drain(
                provider,
                storage,
                &checkpoint,
                &mut active,
                None,
                &mut execution,
            )?;
            if let RunProgress::DrainDiscovery { cursor } = &active.progress {
                active.progress = RunProgress::Discover {
                    cursor: cursor.clone(),
                };
                persist(storage, &checkpoint, Some(&active), &Batch::default(), &[])?;
            }
            if !matches!(
                active.progress,
                RunProgress::Discover { .. } | RunProgress::Reconcile { .. }
            ) {
                break;
            }
        }
        if mode == Mode::Full {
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
            if matches!(active.progress, RunProgress::Acquire) {
                retain_failed_roots(storage, &checkpoint, &active)?;
                active.progress = RunProgress::Absence {
                    after: String::new(),
                };
            }
            while let RunProgress::Absence { after } = &active.progress {
                let keys = storage.unseen(&active.id, after)?;
                if keys.is_empty() {
                    break;
                }
                let mut work = Vec::new();
                for key in &keys {
                    let mut supplied = storage
                        .get(key)?
                        .map(|record| task_metadata(record.metadata))
                        .unwrap_or_default();
                    if let Discovery::Absent { evidence } = provider.absence(key.clone()).action {
                        supplied.observation.deletion = Some(evidence);
                    }
                    supplied.require(AcquisitionIntent::Full);
                    work.push(WorkRequest {
                        root: key.clone(),
                        descriptor: supplied,
                    });
                }
                let mut next_active = active.clone();
                next_active.progress = RunProgress::Absence {
                    after: keys.last().unwrap().clone(),
                };
                storage.capture(&saved(&checkpoint, Some(&next_active)), &active.id, &work)?;
                active = next_active;
                execution.pending_checked = None;
                drain(
                    provider,
                    storage,
                    &checkpoint,
                    &mut active,
                    None,
                    &mut execution,
                )?;
            }
        }
        execution.request_reason = "verification";
        verify(provider, storage, &checkpoint, &mut active, &mut execution)?;
        active.report.failures = storage.failed_roots()?;
        ensure!(
            storage.pending_work()? == active.report.failures.len() as u64,
            "Acquisition work remains unfinished"
        );
        Ok(())
    })();
    execution.notify(storage, &mut active.report, Phase::Committed)?;
    let verification = storage.verification()?;
    active.report.verification_pending = verification.requested > verification.completed;
    active.report.complete = result.is_ok() && !active.report.verification_pending;
    let summary = RunSummary {
        id: active.id.clone(),
        mode,
        started_at: active.started_at,
        completed_at: chrono::Utc::now().timestamp(),
        report: active.report.clone(),
    };
    if active.report.complete {
        checkpoint.watermark = Some(active.started_at);
        checkpoint.last_run = Some(summary.clone());
        checkpoint.provider = active.provider.clone();
    }
    persist(
        storage,
        &checkpoint,
        (!active.report.complete).then_some(&active),
        &Batch::default(),
        &[],
    )?;
    result?;
    ensure!(
        summary.report.complete,
        "Source verification remains unfinished"
    );
    (execution.progress)(Phase::Complete, &summary.report);
    Ok(summary)
}

fn drain(
    provider: &mut (impl Source + ?Sized),
    storage: &mut PostgresStore,
    checkpoint: &Checkpoint,
    active: &mut ActiveRun,
    root: Option<&str>,
    execution: &mut Execution<'_>,
) -> Result<()> {
    execution
        .requests
        .update(&mut active.report, execution.request_reason);
    if execution.request_reason != "verification" {
        execution.request_reason = if matches!(active.progress, RunProgress::Absence { .. }) {
            "confirm_absence"
        } else {
            "acquisition"
        };
    }
    provider
        .acquisition()
        .context("Queued source must supply an acquisition worker")?
        .run(|queue| {
            pipeline::drain(
                provider, storage, checkpoint, active, root, execution, queue,
            )
        })
}

fn retain_failed_roots(
    storage: &mut PostgresStore,
    checkpoint: &Checkpoint,
    active: &ActiveRun,
) -> Result<()> {
    for root in storage.failed_roots()?.into_keys() {
        let mut after = String::new();
        let mut keys = vec![root.clone()];
        while !keys.is_empty() {
            persist(storage, checkpoint, Some(active), &Batch::default(), &keys)?;
            keys = storage.children(&root, &after)?;
            after = keys.last().cloned().unwrap_or_default();
        }
    }
    Ok(())
}

fn verify(
    provider: &mut (impl Source + ?Sized),
    storage: &mut PostgresStore,
    checkpoint: &Checkpoint,
    active: &mut ActiveRun,
    execution: &mut Execution<'_>,
) -> Result<()> {
    let owned_domains: Vec<String> = provider
        .verification_domains()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let domains: Vec<_> = owned_domains.iter().map(String::as_str).collect();
    if domains.is_empty() {
        return Ok(());
    }
    let verification = storage.verification()?;
    if verification.requested <= verification.completed && verification.boundary.is_none() {
        return Ok(());
    }
    storage.seed_verification_roots(&domains)?;
    loop {
        let verification = storage.verification()?;
        let boundary = verification.boundary.unwrap_or(verification.requested);
        let mut cursor = verification.cursor.unwrap_or_default();
        let token = format!("verification:{}:{boundary}", active.id);
        storage.verification_progress(Some(&cursor), boundary, &domains, execution.now)?;
        loop {
            let roots = storage.repair_roots(&cursor, &domains, boundary, VERIFICATION_WINDOW)?;
            if roots.is_empty() {
                break;
            }
            let work: Vec<_> = roots
                .iter()
                .map(|root| {
                    let mut descriptor = TaskDescriptor::default();
                    descriptor.trigger.verification = Some(VerificationKind::Repair);
                    descriptor.require(AcquisitionIntent::Full);
                    WorkRequest {
                        root: root.clone(),
                        descriptor,
                    }
                })
                .collect();
            storage.capture(&saved(checkpoint, Some(active)), &token, &work)?;
            execution.pending_checked = None;
            let result = drain(provider, storage, checkpoint, active, None, execution);
            let states = storage.root_states(&roots)?;
            for root in &roots {
                if !states
                    .get(root)
                    .is_some_and(|(pending, _)| !pending || result.is_ok())
                {
                    break;
                }
                cursor = root.clone();
            }
            storage.verification_progress(Some(&cursor), boundary, &domains, execution.now)?;
            result?;
            ensure!(
                roots.last() == Some(&cursor),
                "Verification work remains unfinished"
            );
        }
        ensure!(
            verification.requested <= verification.completed
                || !storage.verification_roots("", &domains, 1)?.is_empty(),
            "Cannot verify an empty catalogue"
        );
        storage.verification_progress(None, boundary, &domains, execution.now)?;
        let verification = storage.verification()?;
        if verification.requested <= verification.completed {
            return Ok(());
        }
    }
}
