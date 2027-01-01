//! The threads of `liyana test`.

use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use crate::driver::COMPILER_THREAD_STACK_BYTES;

/// As many jobs at the same time as the machine has cores.
pub fn default_jobs() -> NonZeroUsize {
    std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN)
}

struct Queue<J> {
    open: VecDeque<J>,
    /// The jobs that a thread works on. Each of them can still add others.
    running: usize,
}

struct Jobs<J> {
    queue: Mutex<Queue<J>>,
    is_changed: Condvar,
}

/// A job that ends, also with a panic.
struct Running<'a, J>(&'a Jobs<J>);

impl<J> Jobs<J> {
    fn queue(&self) -> MutexGuard<'_, Queue<J>> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next job, or `None` when all jobs are done.
    fn next(&self) -> Option<(J, Running<'_, J>)> {
        let mut queue = self.queue();
        loop {
            if let Some(job) = queue.open.pop_front() {
                queue.running += 1;
                return Some((job, Running(self)));
            }
            if queue.running == 0 {
                return None;
            }
            let changed = self.is_changed.wait(queue);
            queue = changed.unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Adds jobs before those that wait already, so that the files of one test program
    /// can go away before the next programs come.
    fn add(&self, jobs: Vec<J>) {
        let mut queue = self.queue();
        for job in jobs.into_iter().rev() {
            queue.open.push_front(job);
        }
    }
}

impl<J> Drop for Running<'_, J> {
    fn drop(&mut self) {
        self.0.queue().running -= 1;
        self.0.is_changed.notify_all();
    }
}

/// Does `work` for each of `jobs`, for at most `at_once` of them at the same time. The
/// result of `work` is more jobs. There are never more than `most` jobs that are not
/// done, so more threads than that have nothing to do.
pub(crate) fn run_all<J: Send>(
    jobs: impl IntoIterator<Item = J>,
    at_once: NonZeroUsize,
    most: usize,
    work: impl Fn(J) -> Vec<J> + Sync,
) -> anyhow::Result<()> {
    let jobs = Jobs {
        queue: Mutex::new(Queue {
            open: jobs.into_iter().collect(),
            running: 0,
        }),
        is_changed: Condvar::new(),
    };
    std::thread::scope(|scope| {
        let run = || {
            while let Some((job, running)) = jobs.next() {
                jobs.add(work(job));
                drop(running);
            }
        };
        let mut threads = Vec::new();
        for _ in 0..at_once.get().min(most) {
            // The work compiles programs, see `COMPILER_THREAD_STACK_BYTES`.
            let thread = std::thread::Builder::new().stack_size(COMPILER_THREAD_STACK_BYTES);
            #[cfg(test)]
            let run = crate::port_corpus::in_new_thread(run);
            match thread.spawn_scoped(scope, run) {
                Ok(thread) => threads.push(thread),
                Err(error) if threads.is_empty() => return Err(error.into()),
                // The system has no more threads for this process.
                Err(_) => break,
            }
        }
        let results = threads.into_iter().map(|thread| thread.join());
        let results = results.collect::<Vec<_>>();
        match results.iter().any(Result::is_err) {
            true => Err(anyhow::anyhow!("a thread of the test runner panicked")),
            false => Ok(()),
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;

    fn at_once(count: usize) -> NonZeroUsize {
        NonZeroUsize::new(count).expect("not 0")
    }

    #[test]
    fn jobs_can_add_jobs() {
        for threads in [1, 2, 7] {
            let done = Mutex::new(Vec::new());
            let work = |(depth, number): (usize, usize)| {
                done.lock().expect("done").push((depth, number));
                let below = (0..3).map(|it| (depth + 1, number * 3 + it));
                if depth < 4 {
                    below.collect()
                } else {
                    Vec::new()
                }
            };
            run_all([(0, 0)], at_once(threads), 121, work).expect("run");
            let mut done = done.into_inner().expect("done");
            assert_eq!(done.len(), 1 + 3 + 9 + 27 + 81);
            if threads == 1 {
                // The jobs of a job come before the ones that waited.
                assert_eq!(done[..6], [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0), (4, 1)]);
            }
            done.sort();
            done.dedup();
            assert_eq!(done.len(), 121);
        }
        run_all(Vec::<()>::new(), at_once(3), 0, |()| Vec::new()).expect("no jobs");
    }

    #[test]
    fn no_more_jobs_run_than_the_limit() {
        let (running, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let work = |_| {
            most.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(2));
            running.fetch_sub(1, Ordering::SeqCst);
            Vec::new()
        };
        run_all(0..40, at_once(3), 40, work).expect("run");
        assert!((1..=3).contains(&most.into_inner()));
    }

    /// `--jobs 1000000` must not start a million threads.
    #[test]
    fn there_are_no_more_threads_than_jobs() {
        let threads = Mutex::new(std::collections::HashSet::new());
        let work = |_| {
            let thread = std::thread::current().id();
            threads.lock().expect("threads").insert(thread);
            std::thread::sleep(Duration::from_millis(1));
            Vec::new()
        };
        run_all(0..5, at_once(usize::MAX), 5, work).expect("run");
        assert!((1..=5).contains(&threads.into_inner().expect("threads").len()));
    }

    /// A job compiles a program, and the compiler needs more than the 2 MiB that a thread
    /// has by default.
    #[test]
    fn a_job_has_the_stack_of_the_compiler() {
        fn use_stack(levels: usize) -> usize {
            let block = std::hint::black_box([levels as u8; 1024 * 1024]);
            match levels {
                0 => 0,
                _ => use_stack(levels - 1) + usize::from(block[levels] == levels as u8),
            }
        }
        let work = |levels| {
            assert_eq!(use_stack(levels), levels);
            Vec::new()
        };
        run_all([16], at_once(1), 1, work).expect("run");
    }

    #[test]
    fn a_panic_ends_the_run_with_an_error() {
        let done = AtomicUsize::new(0);
        let work = |number: usize| {
            assert_ne!(number, 3, "expected in this test");
            done.fetch_add(1, Ordering::SeqCst);
            Vec::new()
        };
        let error = run_all(0..20, at_once(2), 20, work).expect_err("a panic");
        assert!(error.to_string().contains("panicked"), "{error}");
        assert_eq!(done.into_inner(), 19);
    }
}
