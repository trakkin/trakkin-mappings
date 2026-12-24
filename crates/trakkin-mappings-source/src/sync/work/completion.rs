use super::Execution;
use crate::{
    Acquired, AcquisitionIntent, AcquisitionRequest, TaskDescriptor, TaskRequest, WorkRequest,
    storage::{Task, TaskCompletion},
    sync::*,
};

pub(super) const COMPLETION_BATCH: usize = 64;

const MAX_FAILED_ROOTS: u64 = 100;

pub(super) struct Outcome {
    pub(super) task: Task,
    pub(super) result: Result<Acquired>,
    pub(super) fatal: bool,
}

#[derive(Default)]
pub(super) struct Failures {
    pub(super) retryable: Option<anyhow::Error>,
    pub(super) fatal: Option<anyhow::Error>,
}

impl Failures {
    pub(super) fn finish(self, storage: &mut PostgresStore) -> Result<()> {
        if let Some(error) = self.fatal {
            return Err(error);
        }
        match self.retryable {
            Some(error) if storage.pending_work()? > MAX_FAILED_ROOTS => Err(error),
            _ => Ok(()),
        }
    }
}

pub(super) fn task_metadata(value: Value) -> TaskDescriptor {
    match descriptor(value) {
        Value::Object(fields) => TaskDescriptor::from_metadata(fields),
        _ => TaskDescriptor::default(),
    }
}

pub(super) fn prepare_requests(
    provider: &(impl Source + ?Sized),
    storage: &mut PostgresStore,
    tasks: &[Task],
) -> Result<Vec<AcquisitionRequest>> {
    let staged: Vec<_> = tasks
        .iter()
        .map(|task| TaskRequest {
            key: task.key.clone(),
            descriptor: task.descriptor.clone(),
        })
        .collect();
    let keys: Vec<_> = staged
        .iter()
        .map(|task| {
            provider
                .acquisition_record_key(task)
                .unwrap_or_else(|| task.key.clone())
        })
        .collect();
    let entries = storage.entries(&keys)?;
    let unresolved: Vec<_> = tasks
        .iter()
        .filter(|task| task.descriptor.binding.resolve_parent && task.descriptor.parent.is_none())
        .map(|task| task.key.clone())
        .collect();
    let hints = storage.parent_hints(&unresolved)?;
    let mut requests = Vec::with_capacity(tasks.len());
    let mut scopes = Vec::new();
    for (index, (task, staged)) in tasks.iter().zip(staged).enumerate() {
        let mut request = AcquisitionRequest::new(task.root.clone(), staged);
        request.stored = entries
            .get(&keys[index])
            .filter(|entry| !entry.deleted)
            .map(|entry| descriptor(entry.metadata.clone()));
        if request.task.descriptor.binding.resolve_parent
            && request.task.descriptor.parent.is_none()
        {
            request.task.descriptor.parent = request
                .stored
                .as_ref()
                .and_then(|metadata| metadata["parent"].as_str())
                .map(str::to_owned)
                .or_else(|| hints.get(&task.key).cloned());
        }
        if let Some(scope) = provider.membership_scope(&request.task)? {
            scopes.push((index, task.root.as_str(), scope));
            request.members = Some(Vec::new());
        }
        requests.push(request);
    }
    for (index, child) in storage.child_memberships(&scopes)? {
        requests[index].members.as_mut().unwrap().push(child);
    }
    Ok(requests)
}

pub(super) fn save_completions(
    provider: &(impl Source + ?Sized),
    storage: &mut PostgresStore,
    checkpoint: &Checkpoint,
    active: &mut ActiveRun,
    execution: &mut Execution<'_>,
    outcomes: Vec<Outcome>,
    failures: &mut Failures,
) -> Result<()> {
    let mut completed = Vec::new();
    for outcome in outcomes {
        let task = outcome.task;
        match outcome.result {
            Ok(mut acquired) => {
                let previous: Vec<_> = task
                    .descriptor
                    .binding
                    .previous_parents
                    .as_ref()
                    .map(|parents| parents.iter().collect())
                    .unwrap_or_else(|| task.descriptor.parent.iter().collect());
                for (child, parent) in &acquired.parents {
                    if child == &task.key && provider.parent_domain(child).is_some() {
                        for old in previous.iter().filter(|old| **old != parent) {
                            let reason = format!("{child}:{parent}");
                            acquired.related.push(parent_work(
                                (*old).clone(),
                                child,
                                Some(&reason),
                            ));
                            acquired.related.push(parent_work(
                                parent.clone(),
                                child,
                                Some(&reason),
                            ));
                        }
                    }
                }
                completed.push(TaskCompletion { task, acquired });
            }
            Err(error) => {
                if outcome.fatal || provider.is_fatal_error(&error) {
                    failures.fatal = Some(error);
                } else {
                    let message = error.to_string();
                    if provider.requires_root_restart(&error) {
                        storage.restart_root(&task, &message)?;
                    } else {
                        storage.task_error(&task, &message)?;
                    }
                    failures.retryable = Some(error);
                }
            }
        }
    }
    active.report.fetched += storage.finish_tasks(&completed)?;
    execution.notify(storage, &mut active.report, Phase::Preparing)?;
    persist(storage, checkpoint, Some(active), &Batch::default(), &[])?;

    Ok(())
}

pub(super) fn parent_work(parent: String, child: &str, moved: Option<&str>) -> WorkRequest {
    let mut descriptor = TaskDescriptor {
        trigger: crate::TaskTrigger {
            parent_refresh: true,
            parent_move: moved.map(str::to_owned),
            verification: None,
        },
        ..TaskDescriptor::default()
    };
    descriptor.require(AcquisitionIntent::Full);
    descriptor.requirements.affected.insert(child.into());
    WorkRequest {
        root: parent,
        descriptor,
    }
}
