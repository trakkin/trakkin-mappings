use std::{
    collections::VecDeque,
    sync::mpsc::{RecvTimeoutError, TrySendError},
};

use super::{
    completion::{COMPLETION_BATCH, Failures, Outcome, save_completions},
    finish::finalize,
    *,
};
use crate::{
    AcquisitionRequest, TaskRequest,
    acquisition::{Job, Queue},
};

const SAVE_INTERVAL: Duration = Duration::from_secs(1);

fn identity(task: &Task) -> (String, i64, String) {
    (task.root.clone(), task.generation, task.key.clone())
}

pub(super) fn drain(
    provider: &(impl Source + ?Sized),
    storage: &mut PostgresStore,
    checkpoint: &Checkpoint,
    active: &mut ActiveRun,
    root: Option<&str>,
    execution: &mut Execution<'_>,
    queue: &mut Queue,
) -> Result<()> {
    let mut ready = VecDeque::new();
    let mut tasks = BTreeMap::new();
    let mut reserved = BTreeSet::new();
    let mut outcomes = Vec::new();
    let mut failures = Failures::default();
    let mut next_id = 0;
    let mut exhausted = false;
    let mut last_saved = Instant::now();
    finalize(provider, storage, checkpoint, active, execution)?;
    loop {
        if queue.cancelled() {
            queue.cancel();
            ready.clear();
            exhausted = true;
        }
        if !queue.cancelled() && ready.is_empty() && !exhausted {
            let available =
                storage.tasks_for((COMPLETION_BATCH + reserved.len()).min(BATCH_SIZE), root)?;
            let fresh: Vec<_> = available
                .into_iter()
                .filter(|task| !reserved.contains(&identity(task)))
                .take(COMPLETION_BATCH)
                .collect();
            exhausted = fresh.is_empty();
            for task in fresh {
                reserved.insert(identity(&task));
                let request = AcquisitionRequest::new(
                    task.root.clone(),
                    TaskRequest {
                        key: task.key.clone(),
                        descriptor: task.descriptor.clone(),
                    },
                );
                tasks.insert(next_id, task);
                ready.push_back(Job::new(next_id, request));
                next_id += 1;
            }
            execution.notify(storage, &mut active.report, Phase::Fetching)?;
        }
        while let Some(job) = ready.pop_front() {
            match queue.submit(job) {
                Ok(()) => {}
                Err(TrySendError::Full(job)) => {
                    ready.push_front(job);
                    break;
                }
                Err(TrySendError::Disconnected(_)) => {
                    queue.cancel();
                    ready.clear();
                    exhausted = true;
                    break;
                }
            }
        }
        if !outcomes.is_empty()
            && (outcomes.len() >= COMPLETION_BATCH
                || (ready.is_empty() && exhausted)
                || last_saved.elapsed() >= SAVE_INTERVAL)
        {
            let finished: Vec<_> = outcomes
                .iter()
                .map(|outcome: &Outcome| identity(&outcome.task))
                .collect();
            save_completions(
                provider,
                storage,
                checkpoint,
                active,
                execution,
                std::mem::take(&mut outcomes),
                &mut failures,
            )?;
            for task in finished {
                reserved.remove(&task);
            }
            finalize(provider, storage, checkpoint, active, execution)?;
            exhausted = false;
            last_saved = Instant::now();
            execution.notify(storage, &mut active.report, Phase::Fetching)?;
            continue;
        }
        if tasks.is_empty() && ready.is_empty() {
            if exhausted || queue.cancelled() {
                break;
            }
            continue;
        }
        match queue.receive(Duration::from_millis(100)) {
            Ok(completion) => {
                let task = tasks
                    .remove(&completion.id)
                    .context("Unknown acquisition completion")?;
                if completion.fatal {
                    queue.cancel();
                }
                outcomes.push(Outcome {
                    task,
                    result: completion.result,
                    fatal: completion.fatal,
                });
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                ensure!(
                    queue.cancelled() || tasks.is_empty(),
                    "Acquisition workers stopped with unfinished tasks"
                );
                exhausted = true;
                if outcomes.is_empty() {
                    break;
                }
            }
        }
    }
    failures.finish()
}
