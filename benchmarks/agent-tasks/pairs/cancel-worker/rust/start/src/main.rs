use std::sync::mpsc;
use worker::{pool, summary};

fn main() {
    let (started, is_started) = mpsc::channel();
    let (go_on, may_go_on) = mpsc::channel();
    let created = pool::start(
        move |id| {
            let _ = started.send(id);
            let _ = may_go_on.recv();
        },
        || {},
    );
    let Some(mut worker) = created else {
        std::process::exit(1);
    };
    for id in [1, 2, 3, 4] {
        pool::submit(&worker, id);
    }
    // The worker ends job 1 and is in the middle of job 2 now.
    let _ = is_started.recv();
    let _ = go_on.send(1);
    let _ = is_started.recv();
    pool::cancel(&mut worker);
    drop(go_on);
    println!("{}", summary::text(&pool::wait(worker)));
}
