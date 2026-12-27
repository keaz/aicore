use crate::summary::Summary;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

/// A worker does its jobs one after the other, next to the caller.
pub struct Worker {
    jobs: Option<Sender<i64>>,
    task: JoinHandle<Summary>,
    must_stop: Arc<Mutex<bool>>,
}

fn is_set(flag: &Mutex<bool>) -> bool {
    *flag.lock().unwrap()
}

/// Does jobs until there are no more, or until the flag is set.
fn do_jobs(waiting: &Receiver<i64>, must_stop: &Mutex<bool>, work: impl Fn(i64)) -> Summary {
    let mut done = Vec::new();
    for id in waiting {
        if is_set(must_stop) {
            let left = 1 + waiting.iter().count() as i64;
            return Summary { left, done };
        }
        work(id);
        done.push(id);
    }
    Summary { left: 0, done }
}

/// Starts a worker without jobs. It calls `work` for each job, and `at_end` once after the last
/// one. `None` when the system has no room for another worker.
pub fn start(
    work: impl Fn(i64) + Send + 'static,
    at_end: impl Fn() + Send + 'static,
) -> Option<Worker> {
    let (jobs, waiting) = mpsc::channel();
    let must_stop = Arc::new(Mutex::new(false));
    let flag = Arc::clone(&must_stop);
    let started = thread::Builder::new().spawn(move || {
        let summary = do_jobs(&waiting, &flag, work);
        at_end();
        summary
    });
    match started {
        Ok(task) => Some(Worker {
            jobs: Some(jobs),
            task,
            must_stop,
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
    *worker.must_stop.lock().unwrap() = true;
    finish(worker);
}

/// Waits until the worker has ended.
pub fn wait(worker: Worker) -> Summary {
    match worker.task.join() {
        Ok(summary) => summary,
        Err(_) => Summary {
            left: 0,
            done: Vec::new(),
        },
    }
}
