//! What each function of the runtime can do.
//!
//! The build script reads the C source with `c_source.rs` and writes a table, which is
//! a part of the compiler. The compiler never reads the C source for this.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use super::model::{Costs, Operation, Unknown};

/// Stands for the routines that a block names for what is in it.
pub const CONTENTS: &str = "contents";

/// A panic starts here. What comes after it does not count.
pub const PANICS: &[&str] = &[
    "aic_rt_panic",
    "aic_rt_string_runtime_panic",
    "aic_rt_out_of_memory",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeFunction {
    pub costs: Costs,
    /// Whether it can start a release that runs a routine. When too many of them run
    /// inside each other, the next one waits in a list, and the list needs memory. That
    /// is not in `costs`: it depends on the routine.
    pub nests_releases: bool,
    /// The names of the function pointers that it calls: a parameter, or the
    /// field of a table with the routines for a type.
    pub calls_back: BTreeSet<String>,
    /// The parameters that are the address of a function: the position and the name.
    pub addresses: Vec<(usize, String)>,
    /// The positions of the parameters that are a table with the routines for a type.
    pub tables: Vec<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Runtime {
    pub functions: BTreeMap<String, RuntimeFunction>,
    /// The tables that the runtime has itself, with the names in them.
    pub tables: BTreeMap<String, Vec<String>>,
    /// So many releases can run inside each other before the next one waits.
    pub nested_releases: usize,
}

impl Runtime {
    /// The runtime of a host. Nobody knows what its functions do, but the addresses
    /// that they get are the same.
    pub fn of_host(&self) -> Self {
        let mut runtime = self.clone();
        for function in runtime.functions.values_mut() {
            function.costs = Costs::default();
            function.costs.unknown.insert(Unknown::Host);
        }
        runtime
    }

    pub fn get(&self, name: &str) -> Option<&RuntimeFunction> {
        self.functions.get(name)
    }

    /// The names in the table `name` of the runtime.
    pub fn table(&self, name: &str) -> Option<&[String]> {
        self.tables.get(name).map(Vec::as_slice)
    }

    pub fn starts_panic(name: &str) -> bool {
        PANICS.contains(&name)
    }

    /// The same, without the end of the memory. That does not count for `#[no_panic]`.
    pub fn counts_as_panic(name: &str) -> bool {
        Self::starts_panic(name) && name != "aic_rt_out_of_memory"
    }

    /// One line for each function and each table, with a tab between the fields.
    /// [`Runtime::from_text`] reads it.
    pub fn to_text(&self) -> String {
        let mut text = format!("{}\n", self.nested_releases);
        for (name, function) in &self.functions {
            let operations = function.costs.operations.iter().map(|(operation, always)| {
                let each_time = if *always { "!" } else { "" };
                format!("{}{each_time}", operation.name())
            });
            let addresses = function.addresses.iter();
            let fields = [
                joined(operations),
                joined(function.costs.unknown.iter().map(Unknown::to_text)),
                joined(function.calls_back.iter().cloned()),
                joined(addresses.map(|(at, name)| format!("{at}:{name}"))),
                joined(function.tables.iter().map(usize::to_string)),
                joined(function.nests_releases.then(|| "nests".to_string())),
            ];
            writeln!(text, "{name}\t{}", fields.join("\t")).expect("write to a string");
        }
        for (name, names) in &self.tables {
            writeln!(text, "{name}\t{}", joined(names.iter().cloned())).expect("write to a string");
        }
        text
    }

    pub fn from_text(text: &str) -> Self {
        let mut runtime = Self::default();
        let mut lines = text.lines();
        let nested = lines.next().and_then(|line| line.parse().ok());
        runtime.nested_releases = nested.expect("the number of releases");
        for line in lines {
            let mut fields = line.split('\t');
            let name = fields.next().expect("a name").to_string();
            let fields: Vec<Vec<&str>> = fields
                .map(|field| field.split_ascii_whitespace().collect())
                .collect();
            let strings = |field: &[&str]| -> Vec<String> {
                field.iter().map(|part| (*part).to_string()).collect()
            };
            match fields.as_slice() {
                [names] => {
                    runtime.tables.insert(name, strings(names));
                }
                [operations, unknown, calls_back, addresses, tables, nests] => {
                    let mut function = RuntimeFunction {
                        nests_releases: !nests.is_empty(),
                        calls_back: strings(calls_back).into_iter().collect(),
                        ..RuntimeFunction::default()
                    };
                    for operation in operations {
                        let name = operation.trim_end_matches('!');
                        let mut known = Operation::ALL.into_iter().chain([Operation::Panic]);
                        let known = known.find(|it| it.name() == name);
                        let known = known.expect("an operation");
                        function.costs.add(known, operation.ends_with('!'));
                    }
                    let reasons = unknown.iter().map(|it| Unknown::from_text(it));
                    function.costs.unknown = reasons.collect();
                    let position = |at: &str| at.parse().expect("a position");
                    for address in addresses {
                        let (at, name) = address.split_once(':').expect("a position and a name");
                        function.addresses.push((position(at), name.to_string()));
                    }
                    function.tables = tables.iter().map(|at| position(at)).collect();
                    runtime.functions.insert(name, function);
                }
                _ => panic!("the table of the runtime has the line `{line}`"),
            }
        }
        runtime
    }
}

fn joined(parts: impl IntoIterator<Item = String>) -> String {
    parts.into_iter().collect::<Vec<_>>().join(" ")
}
