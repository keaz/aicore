//! How much memory a program needs. Use it with `#[path = "support/memory.rs"] mod memory;`.
#![cfg(unix)]

use std::path::Path;
use std::process::Command;

/// The most memory that a program had, in bytes.
pub fn peak_memory(program: &Path) -> u64 {
    /// `struct rusage`: two times of 16 bytes, and 14 numbers.
    #[repr(C)]
    struct Usage {
        times: [i64; 4],
        max_rss: i64,
        others: [i64; 13],
    }
    extern "C" {
        fn wait4(pid: i32, status: *mut i32, options: i32, usage: *mut Usage) -> i32;
    }
    let child = Command::new(program).spawn().expect("run program");
    let pid = i32::try_from(child.id()).expect("a process id");
    let mut status = -1;
    let mut usage = Usage {
        times: [0; 4],
        max_rss: 0,
        others: [0; 13],
    };
    // SAFETY: both pointers are valid for the call, and nobody else waits for the child.
    let waited = unsafe { wait4(pid, &mut status, 0, &mut usage) };
    assert_eq!((waited, status), (pid, 0));
    let unit = if cfg!(target_os = "macos") { 1 } else { 1024 };
    u64::try_from(usage.max_rss).expect("a size") * unit
}
