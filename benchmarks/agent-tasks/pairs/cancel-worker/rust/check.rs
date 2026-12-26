use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use worker::pool::{self, Worker};
use worker::summary;

struct Trial {
    worker: Worker,
    started: Receiver<i64>,
    go_on: Sender<i64>,
    ends: Arc<AtomicI64>,
}

fn begin(jobs: &[i64]) -> Trial {
    let (started, is_started) = mpsc::channel();
    let (go_on, may_go_on) = mpsc::channel();
    let ends = Arc::new(AtomicI64::new(0));
    let counter = Arc::clone(&ends);
    let created = pool::start(
        move |id| {
            let _ = started.send(id);
            let _ = may_go_on.recv();
        },
        move || {
            counter.fetch_add(1, Ordering::SeqCst);
        },
    );
    let worker = created.expect("no worker");
    for id in jobs {
        let _ = pool::submit(&worker, *id);
    }
    Trial {
        worker,
        started: is_started,
        go_on,
        ends,
    }
}

/// Lets the worker end so many jobs.
fn go(trial: &Trial, jobs: i64) {
    for _ in 0..jobs {
        let _ = trial.started.recv();
        let _ = trial.go_on.send(1);
    }
}

fn show(name: &str, trial: Trial) {
    let result = pool::wait(trial.worker);
    let ends = trial.ends.load(Ordering::SeqCst);
    println!("{name}: {}, ends {ends}", summary::text(&result));
}

fn main() {
    let mut in_job = begin(&[1, 2, 3, 4, 5]);
    go(&in_job, 2);
    let _ = in_job.started.recv();
    pool::cancel(&mut in_job.worker);
    for _ in 0..3 {
        let _ = in_job.go_on.send(1);
    }
    show("in job 3", in_job);

    let mut idle = begin(&[]);
    pool::cancel(&mut idle.worker);
    show("without a job", idle);

    let mut finished = begin(&[1, 2, 3]);
    pool::finish(&mut finished.worker);
    go(&finished, 3);
    show("finished", finished);

    let mut late = begin(&[1, 2]);
    go(&late, 2);
    pool::cancel(&mut late.worker);
    show("after the last job", late);
}
