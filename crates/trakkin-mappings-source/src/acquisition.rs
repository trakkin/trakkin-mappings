use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    },
    thread,
    time::Duration,
};

use anyhow::{Result, anyhow, ensure};

use crate::{Acquired, AcquisitionRequest};

const COMPLETION_BUFFER: usize = 64;

type Fetch<'a> = dyn Fn(&AcquisitionRequest) -> Result<Acquired> + Sync + 'a;
type AcquiredResults = Vec<Result<Acquired>>;

pub struct Acquisition<'a> {
    concurrency: usize,
    fetch: Box<Fetch<'a>>,
    fatal: fn(&anyhow::Error) -> bool,
}

pub(crate) struct Job {
    id: usize,
    request: Box<AcquisitionRequest>,
}

pub(crate) struct Completion {
    pub id: usize,
    pub result: Result<Acquired>,
    pub fatal: bool,
}

pub(crate) struct Queue {
    input: Option<SyncSender<Job>>,
    output: Receiver<Completion>,
    cancelled: Arc<AtomicBool>,
}

impl Job {
    pub(crate) fn new(id: usize, request: AcquisitionRequest) -> Self {
        Self {
            id,
            request: Box::new(request),
        }
    }
}

impl Queue {
    pub fn submit(&self, job: Job) -> std::result::Result<(), TrySendError<Job>> {
        if self.cancelled() {
            return Err(TrySendError::Disconnected(job));
        }
        match &self.input {
            Some(input) => input.try_send(job),
            None => Err(TrySendError::Disconnected(job)),
        }
    }

    pub fn receive(&self, timeout: Duration) -> std::result::Result<Completion, RecvTimeoutError> {
        self.output.recv_timeout(timeout)
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub fn cancel(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.input.take();
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl<'a> Acquisition<'a> {
    pub fn new(
        concurrency: usize,
        fetch: impl Fn(&AcquisitionRequest) -> Result<Acquired> + Sync + 'a,
        fatal: fn(&anyhow::Error) -> bool,
    ) -> Self {
        Self {
            concurrency,
            fetch: Box::new(fetch),
            fatal,
        }
    }

    pub(crate) fn run<T>(self, run: impl FnOnce(&mut Queue) -> Result<T>) -> Result<T> {
        ensure!(self.concurrency > 0, "Worker concurrency must be positive");
        let (input, jobs) = mpsc::sync_channel::<Job>(self.concurrency);
        let jobs = Mutex::new(jobs);
        let (results, output) = mpsc::sync_channel(COMPLETION_BUFFER);
        let cancelled = Arc::new(AtomicBool::new(false));
        thread::scope(|scope| {
            let mut workers = Vec::new();
            for _ in 0..self.concurrency {
                let jobs = &jobs;
                let results = results.clone();
                let cancelled = cancelled.clone();
                let fetch = &self.fetch;
                let fatal = self.fatal;
                workers.push(scope.spawn(crate::registry::inherit(move || {
                    while !cancelled.load(Ordering::Acquire) {
                        let job = jobs.lock().expect("Acquisition queue poisoned").recv();
                        let Ok(job) = job else { break };
                        if cancelled.load(Ordering::Acquire) {
                            break;
                        }
                        let (result, stop) = match catch_unwind(AssertUnwindSafe(|| {
                            fetch(&job.request)
                        })) {
                            Ok(result) => {
                                let stop = result.as_ref().err().is_some_and(fatal);
                                (result, stop)
                            }
                            Err(_) => (Err(anyhow!("Source acquisition worker panicked")), true),
                        };
                        if stop {
                            cancelled.store(true, Ordering::Release);
                        }
                        if results
                            .send(Completion {
                                id: job.id,
                                result,
                                fatal: stop,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })));
            }
            drop(results);
            let mut queue = Queue {
                input: Some(input),
                output,
                cancelled,
            };
            let result = run(&mut queue);
            drop(queue);
            for worker in workers {
                worker
                    .join()
                    .map_err(|_| anyhow!("Source acquisition worker panicked"))?;
            }
            result
        })
    }

    pub(crate) fn collect(self, tasks: &[AcquisitionRequest]) -> Result<AcquiredResults> {
        if tasks.is_empty() {
            return Ok(Vec::new());
        }
        self.run(|queue| {
            let mut submitted = 0;
            let mut received = 0;
            let mut fatal = None;
            let mut output: Vec<_> = std::iter::repeat_with(|| None).take(tasks.len()).collect();
            loop {
                if queue.cancelled() {
                    queue.cancel();
                }
                while submitted < tasks.len() && !queue.cancelled() {
                    match queue.submit(Job::new(submitted, tasks[submitted].clone())) {
                        Ok(()) => submitted += 1,
                        Err(TrySendError::Full(_)) => break,
                        Err(TrySendError::Disconnected(_)) => {
                            queue.cancel();
                            break;
                        }
                    }
                }
                if received == tasks.len() {
                    break;
                }
                match queue.receive(Duration::from_secs(1)) {
                    Ok(completion) => {
                        received += 1;
                        if completion.fatal {
                            queue.cancel();
                            fatal = completion.result.err();
                        } else {
                            output[completion.id] = Some(completion.result);
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            if let Some(error) = fatal {
                return Err(error);
            }
            ensure!(
                received == tasks.len(),
                "Source returned incomplete acquisition results"
            );
            Ok(output.into_iter().map(Option::unwrap).collect())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::atomic::AtomicUsize, time::Instant};

    use super::*;

    #[test]
    fn the_consumer_can_release_workers_under_output_backpressure() {
        let fetched = AtomicUsize::new(0);
        Acquisition::new(
            2,
            |_| {
                fetched.fetch_add(1, Ordering::SeqCst);
                Ok(Acquired::default())
            },
            |_| false,
        )
        .run(|queue| {
            let started = Instant::now();
            let mut next = 0;
            while fetched.load(Ordering::SeqCst) < COMPLETION_BUFFER + 2 {
                ensure!(started.elapsed() < Duration::from_secs(5));
                let key = format!("media:{next}");
                let request = AcquisitionRequest::new(
                    key.clone(),
                    crate::TaskRequest {
                        key,
                        descriptor: Default::default(),
                    },
                );
                match queue.submit(Job::new(next, request)) {
                    Ok(()) => next += 1,
                    Err(TrySendError::Full(_)) => thread::yield_now(),
                    Err(TrySendError::Disconnected(_)) => panic!("workers disconnected"),
                }
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(fetched.load(Ordering::SeqCst), COMPLETION_BUFFER + 2);
    }
}
