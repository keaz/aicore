use std::sync::{mpsc, Arc, Mutex};
use std::thread;

struct Job {
    id: i64,
    values: Vec<i64>,
}

fn work(jobs: &Mutex<mpsc::Receiver<Job>>, sums: &Mutex<i64>) -> i64 {
    let mut done = 0;
    loop {
        // The lock ends with this statement, so another thread can wait next.
        let Ok(job) = jobs.lock().unwrap().recv() else {
            return done;
        };
        let sum: i64 = job.values.iter().map(|value| value * job.id % 7).sum();
        *sums.lock().unwrap() += sum;
        done += 1;
    }
}

fn main() {
    let (tx, rx) = mpsc::sync_channel(64);
    let rx = Arc::new(Mutex::new(rx));
    let sums = Arc::new(Mutex::new(0));
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let (rx, sums) = (Arc::clone(&rx), Arc::clone(&sums));
            thread::spawn(move || work(&rx, &sums))
        })
        .collect();
    for id in 0..200_000 {
        tx.send(Job {
            id,
            values: vec![id, id + 1, id + 2, id + 3],
        })
        .unwrap();
    }
    drop(tx);
    let done: i64 = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .sum();
    println!("{done} {}", sums.lock().unwrap());
}
