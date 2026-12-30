//! Finds what each function of the runtime can do in its C source. Only the build script
//! and the tests use this file; the compiler has the result, see `runtime.rs`.
//!
//! This reads names, not C: a function that names another one can call it. So the
//! result can have an operation too many. What the reader cannot follow is unknown,
//! and never a function without costs.

use std::collections::BTreeMap;

use super::model::{Costs, Operation, Unknown};
use super::runtime::{Runtime, RuntimeFunction, CONTENTS, PANICS};

const SOURCES: &[&str] = &[
    include_str!("../codegen/runtime/part01.c"),
    include_str!("../codegen/runtime/part02.c"),
    include_str!("../codegen/runtime/part03.c"),
    include_str!("../codegen/runtime/part04.c"),
    include_str!("../codegen/runtime/part05.c"),
    include_str!("../codegen/runtime/json_path.c"),
    include_str!("../codegen/runtime/json_read.c"),
];

/// The functions where the operations happen. All others only call them.
const PRIMITIVES: &[(&str, &[Operation])] = &[
    ("malloc", &[Operation::Allocate]),
    ("aic_rt_try_malloc", &[Operation::Allocate]),
    ("calloc", &[Operation::Allocate]),
    ("aic_rt_block_try_alloc", &[Operation::Allocate]),
    ("aic_rt_block_alloc", &[Operation::Allocate]),
    ("aic_rt_block_calloc", &[Operation::Allocate]),
    ("realloc", &[Operation::Allocate, Operation::Reallocate]),
    ("free", &[Operation::Free]),
    ("aic_rt_block_free", &[Operation::Free]),
    ("aic_rt_retain", &[Operation::Retain]),
    ("aic_rt_shared_owner_add", &[Operation::Retain]),
    ("aic_rt_block_drop_reference", &[Operation::Release]),
    ("aic_rt_shared_owner_drop", &[Operation::Release]),
    ("aic_rt_is_unique", &[Operation::CheckUnique]),
    ("aic_rt_block_hand_over", &[Operation::CrossThread]),
    ("aic_rt_contents_arrive", &[Operation::CheckUnique]),
    // The owners of a handle: `Mutex`, `Task`, `Sender` and others.
    ("aic_rt_owner_added", &[Operation::Retain]),
    ("aic_rt_owner_is_last", &[Operation::Release]),
    ("aic_rt_conc_sender_retain", &[Operation::Retain]),
    ("aic_rt_conc_sender_end", &[Operation::Release]),
    ("aic_rt_conc_receiver_retain", &[Operation::Retain]),
    ("aic_rt_conc_receiver_end", &[Operation::Release]),
    ("aic_rt_net_async_op_retain", &[Operation::Retain]),
    ("aic_rt_net_async_op_end", &[Operation::Release]),
    ("aic_rt_async_op_retain", &[Operation::Retain]),
    ("aic_rt_async_op_end", &[Operation::Release]),
    // The maps that have one storage together, after `read_lock` or `arc_get`.
    ("aic_rt_map_storage_user_added", &[Operation::Retain]),
    ("aic_rt_map_storage_user_is_last", &[Operation::Release]),
];

/// Memory for the runtime itself: lists for its walks, tables of handles, its own
/// settings, and the output that a test captures.
const BOOKKEEPING: &[&str] = &[
    "aic_rt_sys_malloc",
    "aic_rt_sys_calloc",
    "aic_rt_sys_realloc",
    "aic_rt_sandbox_read",
    "aic_rt_mock_buffer_append",
    "aic_rt_mock_buffer_reserve",
];

/// The functions whose costs are only those in `PRIMITIVES`. A value that arrives goes
/// through the same functions as one that leaves, and they do less for it.
const NOT_FOLLOWED: &[&str] = &["aic_rt_contents_arrive"];

/// The functions that free a block without a list when they get no routine for what
/// is in it: the block of a `String` or of a `Vec[Int]`.
const RELEASES: &[&str] = &["aic_rt_release", "aic_rt_vec_release"];

/// Puts off a release when too many run inside each other.
const PUTS_OFF: &str = "aic_rt_release_defer";

/// The two functions that call `PUTS_OFF`.
const RELEASE_STEPS: &[&str] = &["aic_rt_block_drop_reference", "aic_rt_release_perform"];

/// The text that `RELEASES`, `PUTS_OFF` and `NOT_FOLLOWED` rely on.
const RELIES_ON: &[(&str, &str)] = &[
    // Without a routine, this ends before it can use the list, and `aic_rt_release` does
    // not call it.
    (
        "aic_rt_block_drop_reference",
        "if (fn == NULL && (elem_ops == NULL || aic_rt_vec_committed(block) == 0)) { \
         free(ptr); return; }",
    ),
    ("aic_rt_release", "if (ptr != NULL && release_fn == NULL) {"),
    (
        "aic_rt_release",
        "} else if (aic_rt_block_count_down(block, count)) { free(ptr); } } \
         else if (ptr != NULL) { aic_rt_block_drop_reference(",
    ),
    ("aic_rt_vec_drop_buffer", "int ordered = ops != NULL && "),
    // The list gets its first item only when so many releases run inside each other.
    (
        "aic_rt_release_perform",
        "int waits = aic_rt_releases.depth >= AIC_RT_RELEASE_DEPTH || \
         (ordered && aic_rt_releases.len > aic_rt_releases.mark); if (waits) {",
    ),
    (
        "aic_rt_block_drop_reference",
        "if (ordered && aic_rt_release_is_deferring()) {",
    ),
    (
        "aic_rt_release_is_deferring",
        "return aic_rt_releases.len > aic_rt_releases.mark ? 1 : 0;",
    ),
    // A `drop` method starts at zero again.
    (
        "aic_rt_release_suspend",
        "aic_rt_releases.depth = 0; aic_rt_releases.base = aic_rt_releases.len; \
         aic_rt_releases.mark = aic_rt_releases.len;",
    ),
    // No block of a value that arrives gets a copy, and the walk ends at a `Vec`.
    (
        "aic_rt_contents_arrive",
        "aic_rt_contents_hand_over(contents, ops, AIC_RT_OWN);",
    ),
    (
        "aic_rt_block_hand_over",
        "if (*mode == AIC_RT_OWN) { \
         return aic_rt_walks.depth < AIC_RT_LOCK_DEPTH && aic_rt_own(ptr) \
         ? AIC_RT_BLOCK_KEPT : AIC_RT_BLOCK_DONE; }",
    ),
    (
        "aic_rt_vec_hand_over",
        "if (step == AIC_RT_BLOCK_DONE || mode == AIC_RT_OWN) { return; }",
    ),
];

/// The functions of the system that never ask for heap memory. All others can: `fopen`
/// and `pthread_create` do, `fwrite` makes the buffer of its stream, and `snprintf`
/// needs memory for some numbers.
const WITHOUT_MEMORY: &[&str] = &[
    // Numbers.
    "abs",
    "acos",
    "acosh",
    "asin",
    "asinh",
    "atan",
    "atan2",
    "atanh",
    "cbrt",
    "ceil",
    "cos",
    "cosh",
    "exp",
    "expm1",
    "fabs",
    "floor",
    "fmax",
    "fmin",
    "fmod",
    "frexp",
    "hypot",
    "isfinite",
    "isinf",
    "isnan",
    "log",
    "log10",
    "log1p",
    "log2",
    "pow",
    "round",
    "signbit",
    "sin",
    "sinh",
    "sqrt",
    "tan",
    "tanh",
    "trunc",
    // Bytes and text.
    "atoi",
    "inet_ntop",
    "inet_pton",
    "memchr",
    "memcmp",
    "memmove",
    "memset",
    "strchr",
    "strcmp",
    "strcspn",
    "strlen",
    "strncmp",
    "strrchr",
    "strtoimax",
    "strtoll",
    // Files, sockets, processes and time.
    "accept",
    "bind",
    "chdir",
    "chmod",
    "clock_gettime",
    "close",
    "connect",
    "dup2",
    "epoll_create1",
    "epoll_ctl",
    "epoll_wait",
    "fcntl",
    "fstat",
    "fstatat",
    "fsync",
    "ftruncate",
    "getentropy",
    "getenv",
    "getpeername",
    "getpid",
    "getrlimit",
    "getsockname",
    "getsockopt",
    "gettimeofday",
    "ioctl",
    "isatty",
    "kevent",
    "kill",
    "kqueue",
    "listen",
    "lseek",
    "mkdir",
    "mkdirat",
    "nanosleep",
    "open",
    "openat",
    "pipe",
    "poll",
    "pread",
    "read",
    "readlink",
    "recv",
    "recvfrom",
    "rename",
    "renameat",
    "rmdir",
    "send",
    "sendto",
    "setrlimit",
    "setsockopt",
    "shutdown",
    "socket",
    "stat",
    "symlink",
    "unlink",
    "unlinkat",
    "waitid",
    "waitpid",
    "write",
    // The state of an open stream.
    "clearerr",
    "ferror",
    "fflush",
    "fileno",
    "flockfile",
    "ftrylockfile",
    "funlockfile",
    // Threads and signals.
    "pthread_cond_broadcast",
    "pthread_cond_destroy",
    "pthread_cond_init",
    "pthread_cond_signal",
    "pthread_cond_timedwait",
    "pthread_cond_wait",
    "pthread_getspecific",
    "pthread_mutex_destroy",
    "pthread_mutex_init",
    "pthread_mutex_lock",
    "pthread_mutex_unlock",
    "pthread_once",
    "pthread_self",
    "pthread_sigmask",
    "sched_yield",
    "sigaction",
    "sigaddset",
    "sigaltstack",
    "sigemptyset",
    "sigismember",
    "sigpending",
    "sigprocmask",
    "sigtimedwait",
    "sigwait",
    // The end of the process, and the way back to `panic.catch`.
    "_Exit",
    "_exit",
    "_longjmp",
    "_setjmp",
    // Macros of the system.
    "EV_SET",
    "S_ISDIR",
    "S_ISREG",
    "INT64_C",
    "UINT32_C",
    "UINT64_C",
    "WEXITSTATUS",
    "WIFEXITED",
    "WIFSIGNALED",
    "WTERMSIG",
    "__darwin_arm_thread_state64_get_sp",
    // Parts of the language.
    "_Alignas",
    "__asm__",
    "__attribute__",
    "aligned",
    "cleanup",
    "defined",
    "for",
    "if",
    "return",
    "sizeof",
    "switch",
    "while",
];

/// Atomic operations, and functions that are a part of the C compiler.
const WITHOUT_MEMORY_PREFIXES: &[&str] = &["atomic_", "__atomic_", "__builtin_"];

/// The pointers that `calls.rs` follows: the routines for a type, the function that the
/// generated code gives to the runtime, and functions that the runtime gives to itself.
/// Any other pointer is unknown.
const FOLLOWED: &[&str] = &[
    "body",
    "change",
    "close_fn",
    "cmp",
    "drop_fn",
    "entry_fn",
    "eq",
    "fn",
    "hand_over",
    "hold",
    "init_fn",
    "poll_fn",
    "release",
    "retain",
    "run",
    "run_block",
    "share",
];

/// The parts for Windows, for `--check-leaks`, for `--count-memory` and for the allocator
/// of small blocks are left out. They do the same operations at the same places.
const LEFT_OUT: &[&str] = &[
    "_WIN32",
    "AIC_RT_HAS_SMALL_BLOCKS",
    "AIC_RT_CHECK_LEAKS",
    "AIC_RT_COUNT_MEMORY",
    "AIC_RT_CHECK_PROOFS",
];

/// What a function does itself and its calls do not tell.
const OWN: &[(&str, &[Operation])] = &[
    // The elements move to the new buffer, or the value gets one of its own.
    (
        "aic_rt_vec_move_into",
        &[Operation::Reallocate, Operation::Detach],
    ),
    ("aic_rt_vec_extend", &[Operation::Detach]),
    // The same for the bytes of a text that grows.
    (
        "aic_rt_string_room",
        &[Operation::Reallocate, Operation::Detach],
    ),
    // They write a changed text without `memcpy`.
    ("aic_rt_string_change_case", &[Operation::Copy]),
    ("aic_rt_char_from_chars", &[Operation::Copy]),
    // The walk leaves the block that it copied.
    ("aic_rt_string_hand_over", &[Operation::Release]),
    ("aic_rt_box_hand_over", &[Operation::Release]),
    ("aic_rt_vec_hand_over", &[Operation::Release]),
];

/// The functions that write the count of a block: those above, a new block, the steps
/// of a release that `aic_rt_block_drop_reference` starts, the end of a reference when a
/// walk gave the value a copy (see `OWN`), and `aic_rt_own`, which gives a block with
/// one owner a count of one thread again.
const COUNT_WRITERS: &[&str] = &[
    "aic_rt_block_try_alloc",
    "aic_rt_block_calloc",
    "aic_rt_block_count_down",
    "aic_rt_retain",
    "aic_rt_block_hand_over",
    "aic_rt_block_leave",
    "aic_rt_own",
];

/// The numbers that threads change together and that do not count owners.
const OTHER_NUMBERS: &[&str] = &[
    "&header->state",
    "&last",
    "&aic_rt_shared_owner_count",
    "&aic_rt_conc_task_count",
    "&aic_rt_conc_thread_count",
    "&aic_rt_fs_async_count",
    "&aic_rt_tls_async_threads",
    "*threads",
    "&slot->value",
    "&kept->len",
];

/// They copy what their arguments say, see `copies_a_payload`. The second one is a copy
/// that `--count-memory` does not count.
const COPIES: &[&str] = &["memcpy", "aic_rt_copy_value"];

/// Functions that move what they copy. The element comes from the stack.
const MOVES_ONLY: &[&str] = &["aic_rt_vec_of"];

/// The types of the tables with the routines for a type.
const TABLES: &[&str] = &["AicRtElemOps*", "AicRtBoxOps*", "AicRtMapType*"];

/// What a table says about each function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    /// The memory that it asks for, the copies and the owners.
    Costs,
    /// The panics that leave it, and no costs.
    Panics,
    /// The same, and also those that stop at a boundary: in `panic.catch` and in a task. When
    /// a `drop` method panics during another panic, the program ends, and no boundary helps.
    CaughtPanics,
}

/// A panic about a text or a list. The third argument says why it starts.
const TEXT_PANIC: &str = "aic_rt_string_runtime_panic";

/// The reasons of `TEXT_PANIC` that do not count as a panic.
const NO_PANIC: &[&str] = &[
    // A length below 0, or bytes without an address. No value of a program is like this.
    "invalid-arg-slice",
    "invalid-byte-slice",
    "invalid-char-slice",
    "invalid-format-input",
    "invalid-join-input",
    "invalid-part-slice",
    "invalid-string-slice",
    "invalid-values-slice",
    "missing-args-pointer",
    "missing-parts-pointer",
    // More bytes than an `Int` can say. No computer has so much memory, and the end of the
    // memory does not count.
    "byte-count-overflow",
    "output-allocation",
    "output-buffer-overflow",
    "output-size-overflow",
    "replacement-buffer-overflow",
    "segment-count-overflow",
];

/// They panic only without memory, or when a call breaks the `requires` clause of the only
/// function of `std` that calls them. The check of that clause counts.
const HAS_CLAUSE: &[&str] = &["aic_rt_conc_tl_get"];

/// Run their first argument and stop its panic.
const BOUNDARIES: &[&str] = &["aic_rt_catch", "aic_rt_catch_info"];

/// The parameters of the functions that run behind a boundary: the body of `panic.catch` and
/// the closure of a task.
const BEHIND_A_BOUNDARY: &[&str] = &["body", "entry_fn"];

/// Ends the process with a message. The function behind the pointer that it calls writes what
/// is left for the open files, and cannot panic.
const STOPS: &str = "aic_rt_stop";

struct Body {
    text: String,
    parameters: String,
}

/// The runtime of the compiler.
pub fn read(question: Question) -> Runtime {
    read_source(&SOURCES.concat(), question)
}

/// `source` without the panics that do not count, see `NO_PANIC`.
fn without_no_panics(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(start) = rest.find(&format!("{TEXT_PANIC}(")) {
        let end = rest[start..].find(");").map_or(rest.len(), |at| start + at);
        let call = &rest[start..end];
        let is_none = NO_PANIC
            .iter()
            .any(|reason| call.ends_with(&format!("\"{reason}\"")));
        out.push_str(&rest[..if is_none { start } else { end }]);
        // The rest is `);` or `;`.
        rest = &rest[(end + usize::from(is_none)).min(rest.len())..];
    }
    out + rest
}

/// The functions of a C source.
pub fn read_source(source: &str, question: Question) -> Runtime {
    let of_costs = question == Question::Costs;
    let source = match of_costs {
        true => without_comments(source),
        false => without_comments(&without_no_panics(source)),
    };
    let bodies = bodies(&source);
    let mut functions: BTreeMap<String, RuntimeFunction> = BTreeMap::new();
    let mut calls: BTreeMap<&str, Vec<(String, bool)>> = BTreeMap::new();
    for (name, versions) in &bodies {
        let mut function = RuntimeFunction::default();
        for (known, operations) in PRIMITIVES.iter().chain(OWN) {
            if known == name && of_costs {
                for operation in *operations {
                    function.costs.add(*operation, true);
                }
            }
        }
        let mut called = Vec::new();
        if name == PUTS_OFF && of_costs {
            function.nests_releases = true;
        } else if BOOKKEEPING.contains(&name.as_str()) && of_costs {
            // The others look first whether they need it.
            let always = name.starts_with("aic_rt_sys_");
            function.costs.add(Operation::Allocate, always);
            function.costs.add(Operation::Bookkeeping, always);
        } else if !NOT_FOLLOWED.contains(&name.as_str()) && (of_costs || name != STOPS) {
            for body in versions {
                scan_body(body, &bodies, question, &mut function, &mut called);
            }
            if HAS_CLAUSE.contains(&name.as_str()) && !of_costs {
                function.costs.operations.remove(&Operation::Panic);
            }
        }
        for body in versions {
            let parameters = parameters(&body.parameters);
            let addresses = function_parameters(&parameters);
            if addresses.len() > function.addresses.len() {
                function.addresses = addresses;
            }
            let is_table = |part: &&(usize, String)| TABLES.iter().any(|ty| part.1.contains(ty));
            if function.tables.is_empty() {
                let tables = parameters.iter().filter(is_table);
                function.tables = tables.map(|(at, _)| *at).collect();
            }
        }
        functions.insert(name.clone(), function);
        calls.insert(name, called);
    }
    // What is in no C function, such as `malloc`, is a macro.
    for (name, operations) in PRIMITIVES.iter().filter(|_| of_costs) {
        let function = functions.entry((*name).to_string()).or_default();
        for operation in *operations {
            function.costs.add(*operation, true);
        }
    }
    loop {
        let mut changed = false;
        for (name, called) in &calls {
            let mut next = functions[*name].clone();
            for (callee, always) in called {
                let Some(callee) = functions.get(callee) else {
                    continue;
                };
                let (costs, calls_back) = (callee.costs.clone(), callee.calls_back.clone());
                next.costs.join(&costs, *always);
                next.calls_back.extend(calls_back);
                next.nests_releases |= callee.nests_releases;
            }
            if MOVES_ONLY.contains(name) {
                next.costs.operations.remove(&Operation::Copy);
                next.calls_back.clear();
            }
            if next != functions[*name] {
                functions.insert((*name).to_string(), next);
                changed = true;
            }
        }
        if !changed {
            if question == Question::Panics {
                // Who gets such a function does not run it, or runs it behind a boundary.
                for function in functions.values_mut() {
                    let runs = &function.calls_back;
                    function.addresses.retain(|(_, name)| {
                        !BEHIND_A_BOUNDARY.contains(&name.as_str()) || runs.contains(name)
                    });
                }
            }
            let depth = bodies.get("AIC_RT_RELEASE_DEPTH").and_then(|it| it.first());
            return Runtime {
                functions,
                tables: tables(&source),
                nested_releases: depth
                    .and_then(|it| it.text.trim().parse().ok())
                    .unwrap_or(0),
            };
        }
    }
}

/// What a release does when nothing in the block has a routine.
fn release_without_routine() -> Costs {
    let mut costs = Costs::default();
    costs.add(Operation::Release, false);
    costs.add(Operation::Free, false);
    costs
}

/// The names in the tables above that the runtime no longer has, and the
/// functions that write a count without being in a table.
pub fn out_of_date() -> Vec<String> {
    let source = without_comments(&SOURCES.concat());
    let bodies = bodies(&source);
    let known = PRIMITIVES
        .iter()
        .chain(OWN)
        .map(|(name, _)| *name)
        .chain(BOOKKEEPING.iter().copied())
        .chain(MOVES_ONLY.iter().copied())
        .chain(PANICS.iter().copied())
        .chain(COUNT_WRITERS.iter().copied())
        .chain(BOUNDARIES.iter().copied())
        .chain(HAS_CLAUSE.iter().copied())
        .chain([STOPS])
        .chain(RELEASES.iter().copied())
        .chain(NOT_FOLLOWED.iter().copied());
    let mut problems: Vec<String> = known
        .filter(|name| !bodies.contains_key(*name) && !source.contains(&format!("{name}(")))
        .map(|name| format!("the runtime has no `{name}`"))
        .collect();
    for (name, text) in RELIES_ON {
        let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let has_text = |body: &Body| one_line(&body.text).contains(&one_line(text));
        if !bodies.get(*name).is_some_and(|it| it.iter().any(has_text)) {
            problems.push(format!("`{name}` has changed: look at `RELIES_ON` again"));
        }
    }
    let text = SOURCES.concat();
    for reason in NO_PANIC {
        if !text.contains(&format!("\"{reason}\");")) {
            problems.push(format!("no panic of the runtime has the reason `{reason}`"));
        }
    }
    // Each function in a table of the runtime counts as no further release.
    let runtime = read_source(&source, Question::Costs);
    for name in runtime.tables.values().flatten() {
        if runtime.get(name).is_some_and(|it| it.nests_releases) {
            problems.push(format!(
                "`{name}` in a table of the runtime starts a release"
            ));
        }
    }
    for (name, versions) in &bodies {
        let writes = versions.iter().any(|body| writes_count(&body.text));
        let puts_off = versions.iter().any(|body| body.text.contains(PUTS_OFF));
        if puts_off && !RELEASE_STEPS.contains(&name.as_str()) {
            problems.push(format!("`{name}` puts off a release"));
        }
        if writes && !COUNT_WRITERS.contains(&name.as_str()) {
            problems.push(format!("`{name}` writes a count, and no table has it"));
        }
        let counts = versions
            .iter()
            .any(|body| counts_owners_of_a_handle(&body.text));
        if counts && !PRIMITIVES.iter().any(|(known, _)| known == name) {
            problems.push(format!("`{name}` counts something, and no table has it"));
        }
    }
    problems
}

/// Whether the function changes the count of a block, also with `__atomic_..`.
fn writes_count(text: &str) -> bool {
    text.match_indices("->count").any(|(at, field)| {
        let before = &text[..at];
        let after = text[at + field.len()..].trim_start();
        let is_block = before.ends_with("block") || before.ends_with(')');
        let is_changed = ["+=", "-=", "++", "--"]
            .iter()
            .any(|op| after.starts_with(op))
            || (after.starts_with('=') && !after.starts_with("=="));
        let call = &before[before.rfind([';', '{', '}']).map_or(0, |found| found + 1)..];
        let is_atomic = call.contains("__atomic_add") || call.contains("__atomic_sub");
        is_block && (is_changed || is_atomic)
    })
}

fn counts_owners_of_a_handle(text: &str) -> bool {
    ["atomic_fetch_add", "atomic_fetch_sub"].iter().any(|call| {
        text.match_indices(call).any(|(at, _)| {
            let number = text[at..]
                .split_once('(')
                .and_then(|(_, arguments)| arguments.split(',').next());
            number.is_none_or(|number| !OTHER_NUMBERS.contains(&number.trim()))
        })
    })
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The source without comments and without what is in quotes.
fn without_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(c) = rest.chars().next() {
        if rest.starts_with("/*") {
            let end = rest.find("*/").map_or(rest.len(), |at| at + 2);
            rest = &rest[end..];
        } else if rest.starts_with("//") {
            rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
        } else if c == '"' || c == '\'' {
            let mut end = 1;
            let bytes = rest.as_bytes();
            while end < bytes.len() && bytes[end] != c as u8 {
                end += if bytes[end] == b'\\' { 2 } else { 1 };
            }
            out.push(c);
            out.push(c);
            rest = &rest[(end + 1).min(rest.len())..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// The lines without those of `LEFT_OUT`. All other conditions count as true and
/// as false, so a function can have one version for each system.
fn used_lines(source: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    // Whether the condition is in `LEFT_OUT`, and whether its lines are used.
    let mut open: Vec<(bool, bool)> = Vec::new();
    for line in source.lines() {
        let mut words = line.split_whitespace();
        let name = words.clone().nth(1).unwrap_or("");
        let is_known = LEFT_OUT.contains(&name) || {
            let condition = line
                .trim()
                .trim_start_matches("#elif ")
                .trim_start_matches("#if ");
            LEFT_OUT
                .iter()
                .any(|name| condition == format!("defined({name})"))
        };
        match words.next() {
            Some("#if" | "#ifdef") => open.push((is_known, !is_known)),
            Some("#ifndef") => open.push((is_known, true)),
            Some(word @ ("#else" | "#elif")) => {
                if let Some((was_known, is_used)) = open.last_mut() {
                    if *was_known {
                        *is_used = !*is_used;
                    }
                    // `#elif defined(_WIN32)` after another system.
                    let is_left_out = word == "#elif" && is_known;
                    if is_left_out || *was_known {
                        *was_known = is_left_out;
                        *is_used = !is_left_out && *is_used;
                    }
                }
            }
            Some("#endif") => {
                open.pop();
            }
            _ if open.iter().all(|(_, is_used)| *is_used) => lines.push(line),
            _ => {}
        }
    }
    lines
}

/// The functions, the macros and the tables with their text, by name. A function can
/// have one version for each system. Who names a table can call what is in it.
fn bodies(source: &str) -> BTreeMap<String, Vec<Body>> {
    let mut out: BTreeMap<String, Vec<Body>> = BTreeMap::new();
    let lines = used_lines(source);
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        if let Some(define) = line.strip_prefix("#define ") {
            let mut text = define.to_string();
            while text.ends_with('\\') && at + 1 < lines.len() {
                at += 1;
                text.pop();
                text.push_str(lines[at]);
            }
            let name: String = text.chars().take_while(|c| is_name_char(*c)).collect();
            // A macro without parameters can be another name for a function.
            let parameters_end = if text[name.len()..].starts_with('(') {
                text.find(')').map_or(text.len(), |at| at + 1)
            } else {
                name.len()
            };
            out.entry(name).or_default().push(Body {
                text: text[parameters_end..].to_string(),
                parameters: String::new(),
            });
        } else if line.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            let start = at;
            while at < lines.len()
                && !lines[at].trim_end().ends_with(['{', ';'])
                && !lines[at].starts_with('#')
            {
                at += 1;
            }
            let head = lines[start..=at.min(lines.len() - 1)].join("\n");
            let is_type = ["typedef", "struct", "enum", "union", "extern"]
                .iter()
                .any(|word| head.starts_with(word) && !head.contains(") {"));
            if head.trim_end().ends_with(") {") && !is_type {
                let body_start = at + 1;
                while at < lines.len() && !lines[at].starts_with('}') {
                    at += 1;
                }
                if let Some((name, parameters)) = name_and_parameters(&head) {
                    out.entry(name).or_default().push(Body {
                        text: lines[body_start.min(at)..at].join("\n"),
                        parameters,
                    });
                }
            } else if let Some((variable, value)) = head.split_once(" = ") {
                let mut text = value.to_string();
                while !text.trim_end().ends_with(';') && at + 1 < lines.len() {
                    at += 1;
                    text.push('\n');
                    text.push_str(lines[at]);
                }
                let variable = variable.split('[').next().unwrap_or(variable).trim_end();
                let start = variable.rfind(|c| !is_name_char(c)).map_or(0, |at| at + 1);
                out.entry(variable[start..].to_string())
                    .or_default()
                    .push(Body {
                        text,
                        parameters: String::new(),
                    });
            }
        }
        at += 1;
    }
    out
}

/// `f` and `int a, int (*g)(int)` of `static int f(int a, int (*g)(int)) {`.
fn name_and_parameters(head: &str) -> Option<(String, String)> {
    let mut from = 0;
    while let Some(open) = head[from..].find('(').map(|at| at + from) {
        let before = head[..open].trim_end();
        let start = before.rfind(|c| !is_name_char(c)).map_or(0, |at| at + 1);
        let name = &before[start..];
        let end = matching_parenthesis(head, open)?;
        // `__attribute__((..))` comes before the name of the function.
        if head[end + 1..].trim() == "{" {
            return Some((name.to_string(), head[open + 1..end].to_string()));
        }
        from = end + 1;
    }
    None
}

fn matching_parenthesis(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0;
    for (at, c) in text[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + at);
                }
            }
            _ => {}
        }
    }
    None
}

/// Finds the copies, the calls of pointers and the names of other functions.
fn scan_body(
    body: &Body,
    bodies: &BTreeMap<String, Vec<Body>>,
    question: Question,
    function: &mut RuntimeFunction,
    called: &mut Vec<(String, bool)>,
) {
    let text = &body.text;
    let mut at = 0;
    while let Some(start) = text[at..].find(is_name_char).map(|found| found + at) {
        let end = text[start..]
            .find(|c| !is_name_char(c))
            .map_or(text.len(), |found| found + start);
        at = end;
        let name = &text[start..end];
        if name.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        // `int64_t (*eq)(..)` declares a pointer.
        let after = text[end..].trim_start();
        let is_call = after.starts_with('(') && !after.starts_with("(*");
        let is_field = text[..start].ends_with("->") || text[..start].ends_with('.');
        let always = runs_each_time(text, start);
        if is_call && question == Question::Panics && BOUNDARIES.contains(&name) {
            // What it runs is in its arguments.
            at = matching_parenthesis(text, end).unwrap_or(text.len());
            continue;
        }
        if is_call && RELEASES.contains(&name) {
            let open = end + text[end..].find('(').expect("a call");
            let close = matching_parenthesis(text, open).unwrap_or(text.len());
            if text[open + 1..close].trim_end().ends_with("NULL") {
                if question == Question::Costs {
                    function.costs.join(&release_without_routine(), always);
                }
                continue;
            }
        }
        if is_call && is_field {
            call_pointer(name, function);
        } else if is_call && COPIES.contains(&name) {
            let close = matching_parenthesis(text, end).unwrap_or(text.len());
            if question == Question::Costs && copies_a_payload(&text[end + 1..close]) {
                function.costs.add(Operation::Copy, always);
            }
        } else if name == "ops" && text[..start].ends_with("->meta.") {
            if !text[end..].trim_start().starts_with('=') {
                function.calls_back.insert(CONTENTS.to_string());
            }
        } else if is_field {
            // A field with the name of a function.
        } else if bodies.contains_key(name) || PRIMITIVES.iter().any(|(known, _)| *known == name) {
            if !Runtime::starts_panic(name) {
                called.push((name.to_string(), always));
            } else if question != Question::Costs && Runtime::counts_as_panic(name) {
                function.costs.add(Operation::Panic, always);
            }
        } else if is_call && is_function_pointer(name, body) {
            call_pointer(name, function);
        } else if is_call
            && !WITHOUT_MEMORY.contains(&name)
            && !WITHOUT_MEMORY_PREFIXES
                .iter()
                .any(|it| name.starts_with(it))
        {
            let name = name.to_string();
            if name.starts_with("aic_") {
                function.costs.unknown.insert(Unknown::Runtime(name));
            } else if question == Question::Costs {
                // It knows nothing of a panic.
                function.costs.unknown.insert(Unknown::Library(name));
            }
        }
    }
    for (end, _) in text.match_indices("](") {
        // `table[at](..)`: the function in an array.
        let array = &text[..text[..end].rfind('[').unwrap_or(end)];
        let start = array.rfind(|c| !is_name_char(c)).map_or(0, |at| at + 1);
        call_pointer(&array[start..], function);
    }
    for group in called_groups(text) {
        // `(is_tls ? one : other)(..)`: the names count as calls already.
        let mut names = group
            .split(|c| !is_name_char(c))
            .filter(|name| !name.is_empty());
        let last = names.clone().next_back().unwrap_or(group);
        if !(group.contains('?') && names.by_ref().skip(1).all(|name| bodies.contains_key(name))) {
            call_pointer(last, function);
        }
    }
}

fn call_pointer(name: &str, function: &mut RuntimeFunction) {
    if FOLLOWED.contains(&name) {
        function.calls_back.insert(name.to_string());
    } else {
        let name = name.to_string();
        function.costs.unknown.insert(Unknown::Runtime(name));
    }
}

/// `(void (*)(void*))work->fn` of `((void (*)(void*))work->fn)(ptr)`: what is called
/// and is not a name. A type in the parentheses makes it a cast.
fn called_groups(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for (open, _) in text.match_indices('(') {
        let Some(close) = matching_parenthesis(text, open) else {
            continue;
        };
        let group = text[open + 1..close].trim();
        let before = text[..open].trim_end();
        let is_after_name = before.ends_with(is_name_char);
        let word = &before[before.rfind(|c| !is_name_char(c)).map_or(0, |at| at + 1)..];
        let is_statement = ["if", "while", "for", "switch", "return"].contains(&word);
        let is_called = text[close + 1..].starts_with('(');
        if is_called && !(is_after_name && is_statement && word != "return") && !is_type(group) {
            out.push(group);
        }
    }
    out
}

/// Whether the text is a type: `int64_t`, `const unsigned char*`, `AicRtReleaseFn`.
fn is_type(text: &str) -> bool {
    let text = text.trim_end_matches(['*', ' ']);
    let is_word = |word: &str| {
        [
            "char", "const", "double", "float", "int", "long", "signed", "struct", "unsigned",
            "void",
        ]
        .contains(&word)
            || word.ends_with("_t")
            || word == "__int128"
            || word.starts_with("Aic") && word.chars().any(char::is_lowercase)
    };
    // The part of `void (*)(void*)` in front of its parameters.
    text.is_empty() || text.split_whitespace().all(is_word)
}

/// `memcpy` with the size of a type moves one element or one value. All other
/// sizes come from the contents.
fn copies_a_payload(arguments: &str) -> bool {
    let size = arguments.rsplit(", ").next().unwrap_or(arguments).trim();
    let is_type_size = size.starts_with("sizeof")
        || size.chars().all(|c| c.is_ascii_digit())
        || [
            "value.elem",
            "value->elem",
            "elem_size",
            "elem_n",
            "entry_size",
            "(size_t)type->entry_size",
            "(size_t)ops->size",
            "(size_t)size",
            "(size_t)value->size",
            "(size_t)messages->place_size",
        ]
        .contains(&size);
    !is_type_size
}

fn is_function_pointer(name: &str, body: &Body) -> bool {
    let is_word = |text: &str, at: usize| {
        !text[..at].ends_with(is_name_char) && !text[at + name.len()..].starts_with(is_name_char)
    };
    body.parameters
        .match_indices(name)
        .any(|(at, _)| is_word(&body.parameters, at))
        || body.text.contains(&format!("(*{name})("))
        || body.text.contains(&format!(" {name} = "))
}

/// The types of the runtime for the address of a function end like this.
fn is_function_type(name: &str) -> bool {
    name.starts_with("Aic") && ["Fn", "Function"].iter().any(|end| name.ends_with(end))
}

/// The parameters with their positions.
fn parameters(parameters: &str) -> Vec<(usize, String)> {
    let mut depth = 0;
    let mut parts = vec![String::new()];
    for c in parameters.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(String::new());
                continue;
            }
            _ => {}
        }
        parts.last_mut().expect("a part").push(c);
    }
    parts.into_iter().enumerate().collect()
}

/// The parameters that are the address of a function: `void (*run)(void*)`,
/// `AicRtCloseFn close_fn`, `int64_t entry_fn` or `void* poll_fn_raw`.
fn function_parameters(parameters: &[(usize, String)]) -> Vec<(usize, String)> {
    let name = |part: &str| match part.split_once("(*") {
        Some((_, rest)) => rest.split(')').next().unwrap_or("").to_string(),
        None => {
            let name = part.trim().rsplit(|c| !is_name_char(c)).next();
            name.unwrap_or("").to_string()
        }
    };
    parameters
        .iter()
        .filter(|(_, part)| {
            part.contains("(*")
                || part.split_whitespace().any(is_function_type)
                || name(part).trim_end_matches("_raw").ends_with("_fn")
        })
        .map(|(at, part)| (*at, name(part)))
        .collect()
}

/// `static const AicRtElemOps aic_rt_map_text_ops = {..};` and others like it.
fn tables(source: &str) -> BTreeMap<String, Vec<String>> {
    let mut found = BTreeMap::new();
    for ty in TABLES {
        let start = format!("{} ", ty.trim_end_matches('*'));
        for (at, _) in source.match_indices(&start) {
            let rest = &source[at + start.len()..];
            let name: String = rest.chars().take_while(|c| is_name_char(*c)).collect();
            let Some(values) = rest[name.len()..].strip_prefix(" = {") else {
                continue;
            };
            let values = &values[..values.find("};").unwrap_or(values.len())];
            let names = values.split(|c| !is_name_char(c));
            let names = names.filter(|name| name.starts_with("aic_rt_"));
            found.insert(name, names.map(str::to_string).collect());
        }
    }
    found
}

/// Whether the place at `at` runs in every call: outside of a block and of a
/// condition, and without a `return` before it.
fn runs_each_time(text: &str, at: usize) -> bool {
    let before = &text[..at];
    let depth =
        before.matches('{').count() - before.matches('}').count().min(before.matches('{').count());
    let statement = &before[before.rfind([';', '{', '}']).map_or(0, |found| found + 1)..];
    let has_word = |text: &str, word: &str| {
        text.match_indices(word).any(|(found, _)| {
            !text[..found].ends_with(is_name_char)
                && !text[found + word.len()..].starts_with(is_name_char)
        })
    };
    depth == 0
        && !["return", "goto"]
            .iter()
            .any(|word| has_word(&before[..before.len() - statement.len()], word))
        && !["if", "else", "while", "for", "switch", "case"]
            .iter()
            .any(|word| has_word(statement, word))
        && !statement.contains(['?'])
        && !statement.contains("&&")
        && !statement.contains("||")
}
