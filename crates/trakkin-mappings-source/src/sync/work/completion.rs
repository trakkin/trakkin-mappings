use super::Execution;
use crate::{
    Acquired, TaskDescriptor,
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
            Ok(acquired) => {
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
