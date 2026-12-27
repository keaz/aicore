//! The operations of the cost model, see `docs/adr/0004-cost-model.md`.

use std::collections::{BTreeMap, BTreeSet};

/// Work that generated code or the runtime does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Operation {
    Allocate,
    Reallocate,
    Copy,
    Detach,
    Retain,
    Release,
    Free,
    CheckUnique,
    CrossThread,
    Bookkeeping,
    /// A panic starts. Only the analysis for `#[no_panic]` has it, and nothing else.
    Panic,
}

impl Operation {
    /// All operations that cost something.
    pub const ALL: [Operation; 10] = [
        Operation::Allocate,
        Operation::Reallocate,
        Operation::Copy,
        Operation::Detach,
        Operation::Retain,
        Operation::Release,
        Operation::Free,
        Operation::CheckUnique,
        Operation::CrossThread,
        Operation::Bookkeeping,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Operation::Allocate => "allocate",
            Operation::Reallocate => "reallocate",
            Operation::Copy => "copy",
            Operation::Detach => "detach",
            Operation::Retain => "retain",
            Operation::Release => "release",
            Operation::Free => "free",
            Operation::CheckUnique => "check_unique",
            Operation::CrossThread => "cross_thread",
            Operation::Bookkeeping => "bookkeeping",
            Operation::Panic => "panic",
        }
    }
}

/// Why the compiler cannot see everything that a call does.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unknown {
    /// The call goes to the function in a value: a closure or a `dyn` method.
    FunctionValue,
    /// The block names the routine for what is in it.
    Contents,
    /// A C function of the program.
    Extern(String),
    /// A function of the C library or of OpenSSL that can ask for memory.
    Library(String),
    /// Code of the runtime that the reader cannot follow: a call through a pointer,
    /// or a function that it does not find.
    Runtime(String),
    /// On `wasm32` the host has the runtime.
    Host,
    /// The program has no code for the function: a generic function that nothing uses.
    NoInstance,
}

impl Unknown {
    pub fn name(&self) -> &'static str {
        match self {
            Unknown::FunctionValue => "function_value",
            Unknown::Contents => "contents",
            Unknown::Extern(_) => "extern",
            Unknown::Library(_) => "library",
            Unknown::Runtime(_) => "runtime",
            Unknown::Host => "host",
            Unknown::NoInstance => "no_instance",
        }
    }

    /// `library:fopen` or `contents`, for the table of the runtime.
    pub fn to_text(&self) -> String {
        self.to_string().replace(": ", ":")
    }

    pub fn from_text(text: &str) -> Self {
        let function = |name: &str| name.to_string();
        match text.split_once(':') {
            Some(("extern", name)) => Unknown::Extern(function(name)),
            Some(("library", name)) => Unknown::Library(function(name)),
            Some(("runtime", name)) => Unknown::Runtime(function(name)),
            _ => {
                let named = [
                    Unknown::FunctionValue,
                    Unknown::Contents,
                    Unknown::Host,
                    Unknown::NoInstance,
                ];
                let found = named.into_iter().find(|reason| reason.name() == text);
                found.unwrap_or_else(|| panic!("no reason is called `{text}`"))
            }
        }
    }
}

impl std::fmt::Display for Unknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unknown::Extern(function) | Unknown::Library(function) | Unknown::Runtime(function) => {
                write!(f, "{}: {function}", self.name())
            }
            _ => f.write_str(self.name()),
        }
    }
}

/// What one call can do. `true` when it does the operation each time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Costs {
    pub operations: BTreeMap<Operation, bool>,
    pub unknown: BTreeSet<Unknown>,
}

impl Costs {
    pub fn is_empty(&self) -> bool {
        self.operations.is_empty() && self.unknown.is_empty()
    }

    pub fn add(&mut self, operation: Operation, always: bool) {
        *self.operations.entry(operation).or_default() |= always;
    }

    /// Adds what a part does that runs each time, or only sometimes.
    pub fn join(&mut self, part: &Costs, always: bool) {
        for (operation, part_always) in &part.operations {
            self.add(*operation, always && *part_always);
        }
        self.unknown.extend(part.unknown.iter().cloned());
    }
}
