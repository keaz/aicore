use crate::summary::Summary;
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};

/// A worker does its jobs one after the other, next to the caller.
pub struct Worker {
    jobs: Option<Sender<i64>>,
    task: JoinHandle<Summary>,
}

/// Starts a worker without jobs. It calls `work` for each job, and `at_end` once after the last
/// one. `None` when the system has no room for another worker.
pub fn start(
    work: impl Fn(i64) + Send + 'static,
    at_end: impl Fn() + Send + 'static,
) -> Option<Worker> {
    let (jobs, waiting) = mpsc::channel();
    let started = thread::Builder::new().spawn(move || {
        let mut done = Vec::new();
        while let Ok(id) = waiting.recv() {
            work(id);
            done.push(id);
        }
        at_end();
        Summary { done }
    });
    match started {
        Ok(task) => Some(Worker {
            jobs: Some(jobs),
            task,
        }),
        Err(_) => None,
    }
}

/// Gives the worker another job. `false` when it takes no more.
pub fn submit(worker: &Worker, id: i64) -> bool {
    match &worker.jobs {
        Some(jobs) => jobs.send(id).is_ok(),
        None => false,
    }
}

/// No more jobs come. The worker does the ones that it has.
pub fn finish(worker: &mut Worker) {
    worker.jobs = None;
}

/// Stops the worker early.
pub fn cancel(worker: &mut Worker) {
    finish(worker);
}

/// Waits until the worker has ended.
pub fn wait(worker: Worker) -> Summary {
    match worker.task.join() {
        Ok(summary) => summary,
        Err(_) => Summary { done: Vec::new() },
    }
}
