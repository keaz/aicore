//! Optional compiler accounting. Timers nest on the current thread. An object worker
//! points to its spawning phase, but does not take time out of the parent's clock.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use serde::Serialize;

static NEXT: AtomicU64 = AtomicU64::new(1);
static START: OnceLock<Instant> = OnceLock::new();

fn destination() -> Option<&'static Path> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| {
        crate::settings::var_os("LIYANA_COMPILER_WORK_PATH")
            .filter(|name| !name.is_empty())
            .map(PathBuf::from)
    })
    .as_deref()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn cpu_ns() -> Option<u64> {
    use rustix::time::{clock_gettime, ClockId};
    let time = clock_gettime(ClockId::ThreadCPUTime);
    Some(time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn cpu_ns() -> Option<u64> {
    None
}

fn elapsed_ns() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

#[derive(Serialize, Debug)]
struct Event {
    version: u32,
    process: u32,
    id: u64,
    parent: Option<u64>,
    parallel: bool,
    phase: &'static str,
    start_ns: u64,
    elapsed_ns: u64,
    self_ns: u64,
    thread_cpu_ns: Option<u64>,
    self_cpu_ns: Option<u64>,
    work: BTreeMap<&'static str, u64>,
}

struct Frame {
    id: u64,
    phase: &'static str,
    start: u64,
    cpu: Option<u64>,
    children: u64,
    children_cpu: Option<u64>,
    work: BTreeMap<&'static str, u64>,
}

#[derive(Default)]
struct Stack {
    frames: Vec<Frame>,
    events: Vec<Event>,
}

impl Stack {
    fn begin(&mut self, phase: &'static str, start: u64, cpu: Option<u64>) {
        self.frames.push(Frame {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            phase,
            start,
            cpu,
            children: 0,
            children_cpu: Some(0),
            work: BTreeMap::new(),
        });
    }

    fn end(&mut self, now: u64, cpu: Option<u64>, worker_of: Option<u64>) {
        let frame = self.frames.pop().expect("a compiler phase");
        let elapsed_ns = now - frame.start;
        let thread_cpu_ns = cpu
            .zip(frame.cpu)
            .and_then(|(end, start)| end.checked_sub(start));
        let parent = self.frames.last_mut().map(|parent| {
            parent.children += elapsed_ns;
            parent.children_cpu = parent.children_cpu.zip(thread_cpu_ns).map(|(a, b)| a + b);
            parent.id
        });
        self.events.push(Event {
            version: 1,
            process: std::process::id(),
            id: frame.id,
            parent: parent.or(worker_of),
            parallel: worker_of.is_some(),
            phase: frame.phase,
            start_ns: frame.start,
            elapsed_ns,
            self_ns: elapsed_ns - frame.children,
            thread_cpu_ns,
            self_cpu_ns: thread_cpu_ns
                .zip(frame.children_cpu)
                .and_then(|(total, nested)| total.checked_sub(nested)),
            work: frame.work,
        });
    }
}

thread_local! {
    static STACK: RefCell<Stack> = RefCell::new(Stack::default());
}

/// Drop on the thread that started the phase, in reverse nesting order.
#[must_use]
pub struct Phase {
    path: &'static Path,
    worker_of: Option<u64>,
    thread_local: PhantomData<Rc<()>>,
}

fn begin(phase: &'static str, worker_of: Option<u64>) -> Option<Phase> {
    let path = destination()?;
    STACK.with_borrow_mut(|stack| stack.begin(phase, elapsed_ns(), cpu_ns()));
    Some(Phase {
        path,
        worker_of,
        thread_local: PhantomData,
    })
}

#[must_use]
pub fn phase(name: &'static str) -> Option<Phase> {
    begin(name, None)
}

/// A spawned worker uses its own elapsed and CPU clocks, even when it
/// overlaps a sibling or the calling thread is also doing local work.
pub fn worker<T>(task: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let parent =
        destination().and_then(|_| STACK.with_borrow(|stack| stack.frames.last().map(|f| f.id)));
    move || {
        let _phase = begin("worker", parent);
        task()
    }
}

pub fn count(name: &'static str, amount: u64) {
    if destination().is_some() {
        STACK.with_borrow_mut(|stack| {
            if let Some(current) = stack.frames.last_mut() {
                *current.work.entry(name).or_default() += amount;
            }
        });
    }
}

impl Drop for Phase {
    fn drop(&mut self) {
        STACK.with_borrow_mut(|stack| {
            stack.end(elapsed_ns(), cpu_ns(), self.worker_of);
            // Keep the time of serialization and file I/O outside measured scopes.
            if stack.frames.is_empty() {
                if let Err(error) = append(self.path, &stack.events) {
                    eprintln!(
                        "cannot record compiler work at {}: {error}",
                        self.path.display()
                    );
                }
                stack.events.clear();
            }
        });
    }
}

fn append(path: &Path, events: &[Event]) -> io::Result<()> {
    static LOCK: Mutex<()> = Mutex::new(());
    let mut buffer = Vec::new();
    for event in events {
        serde_json::to_writer(&mut buffer, event)?;
        buffer.push(b'\n');
    }
    let _guard = LOCK.lock().expect("compiler work log");
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtract_direct_children_once_and_keep_zero_cpu() {
        let mut stack = Stack::default();
        stack.begin("load", 0, Some(5));
        stack.begin("parse", 1, Some(6));
        stack.begin("lexer", 2, Some(7));
        stack.end(4, Some(7), None);
        stack.end(7, Some(8), None);
        stack.end(10, Some(10), None);
        let events = stack.events;
        assert_eq!(events[0].self_cpu_ns, Some(0));
        assert_eq!(events[1].self_ns, 4);
        assert_eq!(events[2].self_ns, 4);
        assert_eq!(events[2].self_cpu_ns, Some(3));
        assert_eq!(events[0].parent, Some(events[1].id));
        assert_eq!(events[1].parent, Some(events[2].id));
        assert_eq!(events.iter().map(|e| e.self_ns).sum::<u64>(), 10);
    }

    #[test]
    fn worker_clocks_do_not_subtract_from_each_other_or_the_parent() {
        let mut parent = Stack::default();
        parent.begin("objects", 0, Some(10));
        let id = parent.frames[0].id;
        for _ in 0..2 {
            let mut worker = Stack::default();
            worker.begin("worker", 1, None);
            worker.end(9, None, Some(id));
            assert!(worker.events[0].parallel);
            assert_eq!(worker.events[0].parent, Some(id));
            assert_eq!(worker.events[0].self_cpu_ns, None);
        }
        parent.end(10, Some(11), None);
        assert_eq!(parent.events[0].self_ns, 10);
        assert_eq!(parent.events[0].self_cpu_ns, Some(1));
    }
}
