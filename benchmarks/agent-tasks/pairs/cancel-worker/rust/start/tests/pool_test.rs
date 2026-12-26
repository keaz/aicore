use worker::{pool, summary};

#[test]
fn a_finished_worker_does_all_its_jobs() {
    let mut worker = pool::start(|_| {}, || {}).unwrap();
    assert!(pool::submit(&worker, 7));
    assert!(pool::submit(&worker, 8));
    pool::finish(&mut worker);
    let done = pool::wait(worker).done;
    assert_eq!(done.len(), 2);
    assert_eq!(done[1], 8);
}

#[test]
fn a_worker_without_jobs_ends() {
    let mut worker = pool::start(|_| {}, || {}).unwrap();
    pool::finish(&mut worker);
    assert!(summary::text(&pool::wait(worker)).starts_with("done []"));
}
