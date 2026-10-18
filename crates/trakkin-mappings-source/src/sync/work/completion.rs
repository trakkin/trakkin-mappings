use super::Execution;
use crate::{
    Acquired, AcquisitionRequest, TaskDescriptor, TaskRequest, WorkRequest,
    storage::{Task, TaskCompletion},
    sync::*,
};

pub(super) const COMPLETION_BATCH: usize = 64;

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
    pub(super) fn finish(self) -> Result<()> {
        match self.fatal.or(self.retryable) {
            Some(error) => Err(error),
            None => Ok(()),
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
    let unresolved: Vec<_> = tasks
        .iter()
        .filter(|task| task.descriptor.binding.resolve_parent && task.descriptor.parent.is_none())
        .map(|task| task.key.clone())
        .collect();
    let entries = storage.entries(&unresolved)?;
    let hints = storage.parent_hints(&unresolved)?;
    let mut requests = Vec::with_capacity(tasks.len());
    let mut scopes = Vec::new();
    for (index, (task, staged)) in tasks.iter().zip(staged).enumerate() {
        let mut request = AcquisitionRequest::new(task.root.clone(), staged);
        if request.task.descriptor.binding.resolve_parent
            && request.task.descriptor.parent.is_none()
        {
            request.task.descriptor.parent = entries
                .get(&task.key)
                .filter(|entry| !entry.deleted)
                .and_then(|entry| entry.metadata["parent"].as_str())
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
                    storage.task_error(&task, &error.to_string())?;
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
    WorkRequest {
        root: parent,
        descriptor: TaskDescriptor {
            affected: [child.into()].into(),
            trigger: crate::TaskTrigger {
                parent_refresh: true,
                parent_move: moved.map(str::to_owned),
                verification: None,
            },
            ..TaskDescriptor::default()
        },
    }
}
