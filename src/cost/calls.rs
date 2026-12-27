//! Which functions a call in the generated code can run.
//!
//! Most calls name a function. The others go to an address: the code of a closure,
//! a method of a `dyn` value, or a function that the runtime gets as an argument or
//! finds in a table. [`super::values`] follows an address back. When it cannot, all
//! functions of the program with the type of the call are possible: the compiler
//! gives an address no other type, and a value from C code is never one.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use crate::codegen::PANIC_OF_EMPTY_PLACE;

use super::llvm::{
    called_type, callee_and_arguments, names, operands, split_type, Call, Callee, Module,
};
use super::model::{Costs, Operation, Unknown};
use super::releases::Depths;
use super::runtime::{Runtime, RuntimeFunction, CONTENTS};
use super::values::{Origins, Parameter, Part, Values};

/// The call of a function whose address is in a parameter. Who calls the function
/// with the parameter knows the address.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Callback {
    pub parameter: Parameter,
    pub target: Target,
}

/// A function that somebody else has to name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Target {
    /// The type of the function, like `i64 (i8*, i64)`.
    pub ty: String,
    /// Whether it runs inside of a release.
    pub in_release: bool,
    /// Whether the call says that the `requires` clauses of the function are proved.
    pub is_proved: bool,
}

/// What one call can do, up to the next functions of the module.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reached {
    /// What the runtime does.
    pub costs: Costs,
    /// The function that the call names. It gets the arguments of the call.
    pub callee: Option<String>,
    /// The functions of the module that run through an address.
    pub by_address: BTreeSet<String>,
    /// The functions of the runtime that run through an address. Their work is in
    /// `costs`.
    pub in_runtime: BTreeSet<String>,
    /// The addresses that come from a parameter of the function with the call.
    pub callbacks: BTreeSet<Callback>,
    /// Whether the functions above run inside of a release that the call starts.
    pub is_release: bool,
}

/// The routines for a type have these ends in their names, and the runtime calls them
/// by the second name.
const ROUTINES: &[(&str, &str)] = &[
    ("retain", "retain"),
    ("release", "release"),
    // The walk of a release keeps the routine of a block under this name.
    ("release", "fn"),
    ("share", "share"),
    ("clone", "share"),
    ("hand_over", "hand_over"),
    ("hold", "hold"),
    ("eq", "eq"),
    ("cmp", "cmp"),
];

/// The types of the functions that the runtime gets as an argument, for an argument
/// that is a number or an `i8*`.
const ARGUMENTS: &[(&str, &str)] = &[
    ("poll_fn", "i64 (i8*, i8*)"),
    ("drop_fn", "void (i8*)"),
    ("close_fn", "i64 (i64)"),
    ("entry_fn", "i64 (i8*)"),
];

/// A function that the runtime keeps in a slot and calls later.
const KEPT: &[(&str, &str)] = &[("init_fn", "i64 (i8*)")];

/// The runtime calls these with functions of its own, which its code names.
const OF_RUNTIME: &[&str] = &["body", "change", "run", "run_block"];

/// What an analysis looks for in the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    Costs,
    /// The panics that the compiler cannot rule out. The code is that of a build that checks
    /// the proofs, so each check says whether it is proved.
    Panics {
        /// Whether a panic that is over can leave a place without a value for this code.
        has_empty_places: bool,
    },
}

/// A panic with a last argument that says whether the check is proved.
const CHECKED_PANIC: &str = "aic_rt_checked_panic";

/// The functions whose address the program can have, by type and by routine.
#[derive(Default)]
struct Addresses {
    by_type: BTreeMap<String, BTreeSet<String>>,
    routines: BTreeMap<&'static str, BTreeSet<String>>,
}

pub struct Calls<'a> {
    module: &'a Module,
    runtime: &'a Runtime,
    text: &'a str,
    subject: Subject,
    values: Values<'a>,
    addresses: Addresses,
    /// Whether the module has all code that can call its functions and make its
    /// values. This is so for a program, and not for a library.
    is_whole: bool,
    callbacks: BTreeMap<&'a str, BTreeSet<Callback>>,
    origins: RefCell<HashMap<OriginKey, Rc<Origins>>>,
    depths: RefCell<Depths>,
}

/// The place of the call, the number of the argument, and the parts of it.
type OriginKey = (usize, usize, Vec<Part>);

impl<'a> Calls<'a> {
    /// `text` is the text of `module`.
    pub fn new(
        module: &'a Module,
        text: &'a str,
        runtime: &'a Runtime,
        subject: Subject,
        is_whole: bool,
    ) -> Self {
        let mut calls = Self {
            module,
            runtime,
            text,
            subject,
            values: Values::new(module, text),
            addresses: Addresses::default(),
            is_whole,
            callbacks: BTreeMap::new(),
            origins: RefCell::default(),
            depths: RefCell::default(),
        };
        calls.find_addresses();
        calls.find_callbacks();
        calls
    }

    /// The addresses in the parameters of `function` that it calls.
    pub fn callbacks(&self, function: &str) -> impl Iterator<Item = &Callback> {
        self.callbacks.get(function).into_iter().flatten()
    }

    pub(super) fn module(&self) -> &'a Module {
        self.module
    }

    pub(super) fn runtime(&self) -> &'a Runtime {
        self.runtime
    }

    pub(super) fn depths(&self) -> &RefCell<Depths> {
        &self.depths
    }

    /// Whether the program has the address of `function`.
    pub fn has_address(&self, function: &str) -> bool {
        let all = self.addresses.by_type.values();
        all.chain(self.addresses.routines.values())
            .any(|functions| functions.contains(function))
    }

    fn find_addresses(&mut self) {
        let mut in_code: BTreeSet<&str> = BTreeSet::new();
        let mut constants: BTreeSet<&str> = BTreeSet::new();
        for function in self.module.functions.values() {
            for name in &function.addresses {
                if self.module.constants.contains_key(name) {
                    constants.insert(name);
                } else {
                    in_code.insert(name);
                }
            }
        }
        let mut open: Vec<&str> = constants.iter().copied().collect();
        while let Some(constant) = open.pop() {
            let is_table = self.module.tables.contains(constant);
            for name in &self.module.constants[constant] {
                if self.module.constants.contains_key(name) {
                    if constants.insert(name) {
                        open.push(name);
                    }
                } else if is_table {
                    in_code.insert(name);
                } else {
                    for role in roles(name) {
                        let routines = self.addresses.routines.entry(role).or_default();
                        routines.insert(name.clone());
                    }
                }
            }
        }
        // A block of the runtime itself has these, such as one with a text.
        for name in self.runtime.tables.values().flatten() {
            if self.runtime.table(name).is_none() {
                for role in roles(name) {
                    let routines = self.addresses.routines.entry(role).or_default();
                    routines.insert(name.clone());
                }
            }
        }
        for name in in_code {
            if let Some(ty) = self.type_of(name) {
                let ty = ty.to_string();
                let functions = self.addresses.by_type.entry(ty).or_default();
                functions.insert(name.to_string());
            }
        }
    }

    fn type_of(&self, function: &str) -> Option<&str> {
        match self.module.functions.get(function) {
            Some(function) => Some(&function.ty),
            None => self.module.declared.get(function).map(String::as_str),
        }
    }

    /// Finds the parameters that a function calls itself, and those that it hands to
    /// a function that calls them.
    fn find_callbacks(&mut self) {
        let mut callers: BTreeMap<&str, Vec<(&'a str, &'a Call)>> = BTreeMap::new();
        let mut open: BTreeSet<&'a str> = BTreeSet::new();
        for (name, function) in &self.module.functions {
            for call in function.blocks.iter().flat_map(|block| &block.calls) {
                let mut found: BTreeSet<Callback> = BTreeSet::new();
                match &call.callee {
                    Callee::Name(callee) if self.module.functions.contains_key(callee) => {
                        callers.entry(callee).or_default().push((name, call));
                    }
                    Callee::Name(callee) => {
                        let Some(function) = self.runtime.get(callee) else {
                            continue;
                        };
                        for (at, argument) in &function.addresses {
                            let origins = self.origins(name, call, *at, &[]);
                            let ty = self.type_of_argument(call, *at, argument);
                            let target = Target {
                                ty: ty.unwrap_or_default().to_string(),
                                in_release: function.nests_releases,
                                is_proved: false,
                            };
                            found.extend(callbacks(&origins, &target));
                        }
                    }
                    Callee::Pointer => {
                        let (origins, target) = self.pointer(name, call);
                        found.extend(callbacks(&origins, &target));
                    }
                }
                if !found.is_empty() {
                    self.callbacks.entry(name).or_default().extend(found);
                    open.insert(name);
                }
            }
        }
        while let Some(callee) = open.pop_first() {
            for (caller, call) in callers.get(callee).into_iter().flatten() {
                let mut found: BTreeSet<Callback> = BTreeSet::new();
                for callback in self.callbacks(callee) {
                    let Parameter { index, parts } = &callback.parameter;
                    let origins = self.origins(caller, call, *index, parts);
                    found.extend(callbacks(&origins, &callback.target));
                }
                let known = self.callbacks.entry(caller).or_default();
                let before = known.len();
                known.extend(found);
                if known.len() > before {
                    open.insert(caller);
                }
            }
        }
    }

    /// The arguments of a call, each with its type.
    fn arguments(&self, call: &Call) -> Vec<&str> {
        callee_and_arguments(&self.text[call.at.clone()])
            .map(|(_, arguments)| operands(arguments))
            .unwrap_or_default()
    }

    /// The type of the function at an address that the runtime gets.
    fn type_of_argument(&self, call: &Call, at: usize, name: &str) -> Option<&str> {
        let (ty, _) = split_type(self.arguments(call).get(at)?);
        match ty.strip_suffix(")*") {
            Some(_) => ty.strip_suffix('*'),
            None => argument_type(name),
        }
    }

    fn origins(&self, function: &str, call: &Call, argument: usize, parts: &[Part]) -> Rc<Origins> {
        let key = (call.at.start, argument, parts.to_vec());
        if let Some(origins) = self.origins.borrow().get(&key) {
            return origins.clone();
        }
        let origins = Rc::new(match self.arguments(call).get(argument) {
            Some(argument) => self.values.origins(function, split_type(argument).1, parts),
            None => Origins::open(),
        });
        self.origins.borrow_mut().insert(key, origins.clone());
        origins
    }

    /// The address that `call` goes to, and the type of the function there.
    fn pointer(&self, function: &str, call: &Call) -> (Origins, Target) {
        let instruction = &self.text[call.at.clone()];
        let origins = match callee_and_arguments(instruction) {
            Some((address, _)) => self.values.origins(function, address, &[]),
            None => Origins::open(),
        };
        let target = Target {
            ty: called_type(instruction).unwrap_or_default(),
            in_release: false,
            is_proved: call.is_proved,
        };
        (origins, target)
    }

    /// What `call` in the code of `function` can do.
    pub fn reached(&self, function: &str, call: &Call) -> Reached {
        self.with_list(self.reached_without_list(function, call))
    }

    /// Everything that can run as `target`.
    pub fn with_target(&self, target: &Target) -> Reached {
        self.with_list(self.target_without_list(target))
    }

    /// Like [`Calls::reached`], without the memory for releases that have to wait.
    pub(super) fn reached_without_list(&self, function: &str, call: &Call) -> Reached {
        let mut reached = Reached::default();
        let callee = match &call.callee {
            Callee::Pointer => {
                let (origins, target) = self.pointer(function, call);
                self.join_origins(&origins, &target, &mut reached);
                return reached;
            }
            Callee::Name(callee) => callee.as_str(),
        };
        let is_of_llvm = callee.starts_with("llvm.") && !callee.contains(".mem");
        if is_of_llvm || Runtime::starts_panic(callee) || callee == CHECKED_PANIC {
            if self.is_open_panic(call, callee) {
                reached.costs.add(Operation::Panic, true);
            }
            return reached;
        }
        if callee == PANIC_OF_EMPTY_PLACE && !self.has_empty_places() {
            return reached;
        }
        if self.module.functions.contains_key(callee) {
            reached.callee = Some(callee.to_string());
            for callback in self.callbacks(callee) {
                let Parameter { index, parts } = &callback.parameter;
                let origins = self.origins(function, call, *index, parts);
                self.join_origins(&origins, &callback.target, &mut reached);
            }
            return reached;
        }
        let Some(of_runtime) = self.runtime.get(callee) else {
            let reason = Unknown::Extern(callee.to_string());
            reached.costs.unknown.insert(reason);
            return reached;
        };
        reached.is_release = of_runtime.nests_releases;
        reached.costs.join(&of_runtime.costs, true);
        for (at, argument) in &of_runtime.addresses {
            let origins = self.origins(function, call, *at, &[]);
            match self.type_of_argument(call, *at, argument) {
                Some(ty) => {
                    let target = Target {
                        ty: ty.to_string(),
                        in_release: of_runtime.nests_releases,
                        is_proved: false,
                    };
                    self.join_origins(&origins, &target, &mut reached);
                }
                None => {
                    reached.costs.unknown.insert(Unknown::FunctionValue);
                }
            }
        }
        for at in &of_runtime.tables {
            self.join_table(call, *at, of_runtime, &mut reached);
        }
        // The routines are in an argument, or in the block and in the handle.
        let is_given = !(of_runtime.addresses.is_empty() && of_runtime.tables.is_empty());
        if !is_given || of_runtime.calls_back.contains(CONTENTS) {
            self.join_kept(of_runtime, &mut reached);
        }
        reached
    }

    fn has_empty_places(&self) -> bool {
        match self.subject {
            Subject::Costs => true,
            Subject::Panics { has_empty_places } => has_empty_places,
        }
    }

    /// Whether `call` is a panic that no proof rules out. One that depends on the call of the
    /// function with it belongs to that call.
    fn is_open_panic(&self, call: &Call, callee: &str) -> bool {
        self.subject != Subject::Costs
            && match callee {
                CHECKED_PANIC => self.proof_of(call) == Some("0"),
                _ => Runtime::counts_as_panic(callee),
            }
    }

    /// Whether `call` is the panic of a `requires` clause of the function with it. Its last
    /// argument is what the caller says about the proof.
    pub fn is_panic_of_caller(&self, call: &Call) -> bool {
        matches!(&call.callee, Callee::Name(name) if name == CHECKED_PANIC)
            && self
                .proof_of(call)
                .is_none_or(|proof| proof.starts_with('%'))
    }

    fn proof_of(&self, call: &Call) -> Option<&str> {
        Some(split_type(self.arguments(call).last()?).1)
    }

    /// Joins the routines of the table that the runtime gets as an argument.
    fn join_table(
        &self,
        call: &Call,
        at: usize,
        function: &RuntimeFunction,
        reached: &mut Reached,
    ) {
        match self
            .arguments(call)
            .get(at)
            .map(|argument| split_type(argument).1)
        {
            // Plain values need no routine.
            Some("null") => {}
            Some(argument) if !argument.starts_with('%') => {
                for name in names(argument) {
                    self.join_routines(&name, &function.calls_back, reached);
                }
            }
            _ => self.join_kept(function, reached),
        }
    }

    pub(super) fn target_without_list(&self, target: &Target) -> Reached {
        let mut reached = Reached {
            is_release: target.in_release,
            ..Reached::default()
        };
        self.join_with_type(&target.ty, &mut reached);
        reached
    }

    /// What the function `name` of the runtime calls when nobody knows its arguments.
    pub(super) fn kept_without_list(&self, function: &RuntimeFunction) -> Reached {
        let mut reached = Reached {
            is_release: function.nests_releases,
            ..Reached::default()
        };
        self.join_kept(function, &mut reached);
        reached
    }

    fn join_with_type(&self, ty: &str, reached: &mut Reached) {
        let functions = self.addresses.by_type.get(ty);
        // Without any function, something about the call is not as it should be.
        if functions.is_none() || !self.is_whole {
            reached.costs.unknown.insert(Unknown::FunctionValue);
        }
        for function in functions.into_iter().flatten() {
            self.join_address(function, reached);
        }
    }

    fn join_origins(&self, origins: &Origins, target: &Target, reached: &mut Reached) {
        reached.is_release |= target.in_release;
        for function in &origins.functions {
            self.join_address(function, reached);
        }
        reached.callbacks.extend(callbacks(origins, target));
        if origins.is_open {
            self.join_with_type(&target.ty, reached);
        }
    }

    /// Joins a function that runs through its address, with arguments that nobody
    /// knows.
    fn join_address(&self, function: &str, reached: &mut Reached) {
        if self.module.functions.contains_key(function) {
            reached.by_address.insert(function.to_string());
        } else if let Some(of_runtime) = self.runtime.get(function) {
            if reached.in_runtime.insert(function.to_string()) {
                reached.costs.join(&of_runtime.costs, false);
                self.join_kept(of_runtime, reached);
            }
        } else {
            let reason = Unknown::Extern(function.to_string());
            reached.costs.unknown.insert(reason);
        }
    }

    /// Joins the routines of a table that the runtime calls, also those of a table that
    /// it names.
    fn join_routines(&self, table: &str, calls_back: &BTreeSet<String>, reached: &mut Reached) {
        for name in self.table(table) {
            if self.is_table(name) {
                self.join_routines(name, calls_back, reached);
            } else if roles(name).iter().any(|role| calls_back.contains(*role)) {
                self.join_address(name, reached);
            }
        }
    }

    fn is_table(&self, name: &str) -> bool {
        self.module.constants.contains_key(name) || self.runtime.table(name).is_some()
    }

    /// The names in a table of the module or of the runtime.
    fn table(&self, name: &str) -> &[String] {
        let of_module = self.module.constants.get(name).map(Vec::as_slice);
        self.runtime.table(name).or(of_module).unwrap_or_default()
    }

    /// Joins the routines that a block names for what is in it, and the functions that
    /// the runtime keeps in a slot: all that the program has.
    fn join_kept(&self, function: &RuntimeFunction, reached: &mut Reached) {
        for name in &function.calls_back {
            if ROUTINES.iter().any(|(_, role)| role == name) {
                if !self.is_whole {
                    reached.costs.unknown.insert(Unknown::Contents);
                }
                let routines = self.addresses.routines.get(name.as_str());
                for routine in routines.into_iter().flatten() {
                    self.join_address(routine, reached);
                }
            } else if let Some((_, ty)) = KEPT.iter().find(|(kept, _)| kept == name) {
                self.join_with_type(ty, reached);
            } else if name != CONTENTS
                && argument_type(name).is_none()
                && !OF_RUNTIME.contains(&name.as_str())
            {
                reached.costs.unknown.insert(Unknown::FunctionValue);
            }
        }
    }
}

/// The function pointers in the runtime that this file does not know.
pub fn unknown_callbacks(runtime: &Runtime) -> Vec<String> {
    let is_known = |name: &str| {
        name == CONTENTS
            || ROUTINES.iter().any(|(_, role)| *role == name)
            || KEPT.iter().any(|(kept, _)| *kept == name)
            || argument_type(name).is_some()
            || OF_RUNTIME.contains(&name)
    };
    let callbacks = runtime.functions.iter().flat_map(|(function, known)| {
        let names = known.calls_back.iter().filter(|name| !is_known(name));
        names.map(move |name| format!("`{function}` calls `{name}`"))
    });
    callbacks.collect()
}

/// How the runtime calls the routine `name` for a type. A routine with another name
/// can be any of them.
fn roles(name: &str) -> Vec<&'static str> {
    let is_named = |end: &str| {
        name.ends_with(&format!(".{end}"))
            || name.ends_with(&format!("_{end}"))
            || name.contains(&format!("_{end}_"))
    };
    let found: Vec<&str> = ROUTINES
        .iter()
        .filter(|(end, _)| is_named(end))
        .map(|(_, role)| *role)
        .collect();
    match found.is_empty() {
        true => ROUTINES.iter().map(|(_, role)| *role).collect(),
        false => found,
    }
}

fn argument_type(name: &str) -> Option<&'static str> {
    let name = name.trim_end_matches("_raw");
    let found = ARGUMENTS.iter().find(|(argument, _)| *argument == name);
    found.map(|(_, ty)| *ty)
}

fn callbacks<'o>(origins: &'o Origins, target: &'o Target) -> impl Iterator<Item = Callback> + 'o {
    origins.parameters.iter().map(move |parameter| Callback {
        parameter: parameter.clone(),
        target: target.clone(),
    })
}
