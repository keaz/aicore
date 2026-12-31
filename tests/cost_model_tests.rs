//! The operations that programs cost, and the places in the source that they
//! belong to. The model is in `docs/adr/0004-cost-model.md`.

#[path = "../src/cost/c_source.rs"]
mod c_source;
#[path = "cost_model/mod.rs"]
mod cost_model;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use c_source::Question;
use cost_model::events::{Event, Origin, Trace};
use cost_model::llvm::{Module, Place};
use cost_model::model::{Costs, Operation, Unknown};
use cost_model::runtime::Runtime;
use cost_model::summary::Summaries;
use cost_model::trace::{compile, same_file, Compiled, FileSites, Sites};
use cost_model::{model, runtime};
use liyana::codegen::ArtifactKind;
use liyana::cost;
use liyana::cost::calls::{unknown_callbacks, Subject};
use liyana::ownership::{KeptValue, Mode};

const CASES: &str = "tests/cost_model/cases";

fn cases() -> Vec<PathBuf> {
    let mut cases: Vec<PathBuf> = fs::read_dir(CASES)
        .expect("read the cases")
        .map(|entry| entry.expect("a case").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "aic"))
        .collect();
    cases.sort();
    assert!(!cases.is_empty());
    cases
}

/// A compiled program with its trace.
struct Traced {
    compiled: Compiled,
    module: Module,
    trace: Trace,
}

fn trace_of(file: &Path, artifact: ArtifactKind, runtime: &Runtime) -> Traced {
    let compiled =
        compile(file, artifact).unwrap_or_else(|error| panic!("{}: {error}", file.display()));
    trace_of_compiled(compiled, artifact, runtime)
}

fn trace_of_compiled(compiled: Compiled, artifact: ArtifactKind, runtime: &Runtime) -> Traced {
    let module = Module::read(&compiled.llvm);
    let is_whole = artifact == ArtifactKind::Exe;
    let trace = Trace::read(&module, &compiled.llvm, runtime, Subject::Costs, is_whole);
    assert_eq!(
        trace.problems,
        Vec::<String>::new(),
        "{}",
        compiled.front.file
    );
    Traced {
        compiled,
        module,
        trace,
    }
}

impl Traced {
    fn text(&self) -> String {
        render(&self.compiled, &self.module, &self.trace)
    }

    fn costs_of(&self, function: &str) -> Costs {
        let symbols: BTreeSet<&str> = self
            .module
            .functions
            .iter()
            .filter(|(_, code)| {
                code.source
                    .as_ref()
                    .is_some_and(|source| source.function == function)
            })
            .map(|(symbol, _)| symbol.as_str())
            .collect();
        assert_eq!(symbols.len(), 1, "functions with the name {function}");
        let summaries = Summaries::new(self.trace.clone());
        total(&summaries, symbols.first().expect("a function"))
    }
}

/// Everything that a call of a function can do, over all calls.
fn total(summaries: &Summaries, symbol: &str) -> Costs {
    summaries.costs(symbol).expect("code of the function")
}

/// `allocate, copy?`: the `?` means that something at run time decides.
fn operations(costs: &Costs) -> String {
    let known = costs.operations.iter().map(|(operation, always)| {
        format!("{}{}", operation.name(), if *always { "" } else { "?" })
    });
    let unknown = costs
        .unknown
        .iter()
        .map(|reason| format!("unknown ({reason})"));
    let all: Vec<String> = known.chain(unknown).collect();
    if all.is_empty() {
        "nothing".to_string()
    } else {
        all.join(", ")
    }
}

/// The compiler numbers the functions that it adds. A change elsewhere gives other
/// numbers.
fn name_of(symbol: &str) -> String {
    if symbol.starts_with("__aic_") {
        symbol.replace(|c: char| c.is_ascii_digit(), "")
    } else {
        symbol.to_string()
    }
}

/// Each function of the entry file with its decisions, its places and what the
/// code at each place does.
fn render(compiled: &Compiled, module: &Module, trace: &Trace) -> String {
    let file = compiled.front.file.as_str();
    let sites = Sites::read(&compiled.front);
    let site = &sites.files[file];
    let events = sites
        .events(trace, file)
        .unwrap_or_else(|problem| panic!("{problem}"));
    let mut by_symbol: BTreeMap<(usize, &str), Vec<&Event>> = BTreeMap::new();
    for (symbol, code) in &module.functions {
        if let Some(source) = code
            .source
            .as_ref()
            .filter(|source| same_file(&source.file, file))
        {
            by_symbol.insert((source.line, symbol), Vec::new());
        }
    }
    for event in &events {
        by_symbol
            .get_mut(&(event.source.line, event.symbol.as_str()))
            .expect("a function of the file")
            .push(event);
    }
    let summaries = Summaries::new(trace.clone());
    let mut out = String::new();
    for ((_, symbol), events) in &by_symbol {
        let source = module.functions[*symbol].source.as_ref().expect("a source");
        let total = total(&summaries, symbol);
        let names: Vec<&str> = total
            .operations
            .keys()
            .map(|operation| operation.name())
            .collect();
        let _ = writeln!(out, "{} ({})", source.function, name_of(symbol));
        let _ = writeln!(
            out,
            "  in all: {}{}",
            if names.is_empty() {
                "nothing".to_string()
            } else {
                names.join(", ")
            },
            total
                .unknown
                .iter()
                .map(|reason| format!(", unknown ({reason})"))
                .collect::<String>()
        );
        for (name, mode) in parameters(compiled, &source.function) {
            let _ = writeln!(out, "  parameter {name}: {mode}");
        }
        for kept in &compiled.front.ir.ownership.data.kept {
            if kept.function == source.function && same_file(&kept.file, file) {
                render_decision(kept, site, events, &mut out);
            }
        }
        render_places(events, &summaries, module, &mut out);
    }
    let without_place = trace.events.iter().filter(|event| event.place.is_none());
    let mut lines: Vec<String> = without_place
        .map(|event| {
            let (origin, name) = (event.origin.name(), name_of(&event.symbol));
            format!("{origin}: {name}: {}\n", operations(&event.costs))
        })
        .collect();
    lines.sort();
    out.extend(lines);
    out
}

/// Which parameters the function borrows, and which it takes. A plain value has
/// neither.
fn parameters(compiled: &Compiled, function: &str) -> Vec<(String, &'static str)> {
    let modes = compiled
        .front
        .parameter_modes()
        .expect("a program without errors");
    let items = compiled.front.package_items();
    let functions = items.flat_map(|(index, _)| compiled.front.ir.items[index].functions());
    functions
        .filter(|declared| declared.name == function)
        .flat_map(|declared| modes.get(&declared.symbol).into_iter().flatten())
        .map(|mode| {
            let name = match mode.mode {
                Mode::Borrows => "borrow",
                Mode::Takes => "take",
            };
            (mode.name.clone(), name)
        })
        .collect()
}

fn render_decision(kept: &KeptValue, site: &FileSites, events: &[&Event], out: &mut String) {
    let (line, column) = site.place(kept.span.start);
    let _ = write!(out, "  {line}:{column} ");
    match kept.share {
        None => {
            let _ = writeln!(out, "move of {}", kept.value);
        }
        Some(share) => {
            let owners = second_owners(kept, site, events);
            let found: Vec<String> = owners
                .iter()
                .map(|event| {
                    let (line, column) = event.place.expect("a place");
                    format!("{} at {line}:{column}", operations(&event.costs))
                })
                .collect();
            let _ = writeln!(
                out,
                "share of {} ({}): {}",
                kept.value,
                share.reason.name(),
                if found.is_empty() {
                    "nothing".to_string()
                } else {
                    found.join(", ")
                }
            );
        }
    }
}

fn render_places(events: &[&Event], summaries: &Summaries, module: &Module, out: &mut String) {
    let mut places: BTreeMap<_, Vec<&Event>> = BTreeMap::new();
    for event in events {
        places.entry(event.place).or_default().push(event);
    }
    for (place, events) in places {
        let (line, column) = place.expect("a place");
        let _ = writeln!(
            out,
            "  {line}:{column} {}{}",
            events[0].origin.name(),
            if events.iter().any(|event| event.in_loop) {
                ", in a loop"
            } else {
                ""
            }
        );
        let mut lines: Vec<(String, usize)> = Vec::new();
        for event in events {
            let mut parts = Vec::new();
            if !event.costs.is_empty() {
                parts.push(operations(&event.costs));
            }
            let calls = event.calls.iter().map(|symbol| ("calls", symbol));
            let by_address = event.by_address.iter().map(|symbol| ("can run", symbol));
            for (word, symbol) in calls.chain(by_address) {
                let source = module.functions[symbol].source.as_ref().expect("a source");
                parts.push(format!(
                    "{word} {}: {}",
                    source.function,
                    operations(&total(summaries, symbol))
                ));
            }
            for callback in &event.callbacks {
                parts.push(format!("calls parameter {}", callback.parameter.index + 1));
            }
            let text = parts.join("; ");
            match lines.iter_mut().find(|(line, _)| *line == text) {
                Some((_, count)) => *count += 1,
                None => lines.push((text, 1)),
            }
        }
        for (text, count) in lines {
            let times = if count > 1 {
                format!("{count} times ")
            } else {
                String::new()
            };
            let _ = writeln!(out, "    {times}{text}");
        }
    }
}

/// Whether the code gives a value a second owner here.
fn is_second_owner(event: &Event) -> bool {
    ["aic_mem_retain", "aic_mem_share"]
        .iter()
        .any(|helper| event.callee.starts_with(helper))
}

fn second_owners<'a>(kept: &KeptValue, site: &FileSites, events: &[&'a Event]) -> Vec<&'a Event> {
    let owners: Vec<&Event> = events
        .iter()
        .copied()
        .filter(|event| is_second_owner(event))
        .collect();
    site.events_of_decision(kept.span, &owners)
}

/// C code that hides its memory. The reader finds it, or says that it does not know.
#[test]
fn an_allocation_that_c_code_hides_is_never_absent() {
    let source = r#"
#define GROW(size) helper(size)
#define OTHER_NAME helper

static void* helper(size_t size) {
    return malloc(size);
}
static void* deep(size_t size) {
    return helper(size);
}
void* behind_a_helper(size_t size) {
    return deep(size);
}
void* behind_a_macro(size_t size) {
    return GROW(size);
}
void* behind_another_name(size_t size) {
    return OTHER_NAME(size);
}
static const Routines routines = {
    helper,
};
void* behind_a_table(size_t size) {
    const Routines* table = &routines;
    return table->make(size);
}
void* behind_a_parameter(void* (*make)(size_t), size_t size) {
    return make(size);
}
void* behind_a_star(void* (*make)(size_t), size_t size) {
    return (*make)(size);
}
void* behind_a_variable(int64_t raw, size_t size) {
    MakeFn make = (MakeFn)raw;
    return make(size);
}
void* behind_a_field(const Work* work, size_t size) {
    return work->make(size);
}
void* behind_a_cast(const Work* work, size_t size) {
    return ((void* (*)(size_t))work->raw)(size);
}
void* behind_an_index(size_t size) {
    return table[size](size);
}
void* behind_a_routine(void* (*retain)(void*), void* slot) {
    return retain(slot);
}
void* in_the_library(const char* path) {
    return fopen(path, "r");
}
void* after_a_space(const char* path) {
    return fopen (path, "r");
}
void* in_a_missing_function(size_t size) {
    return aic_rt_missing(size);
}
int64_t nothing(const char* text) {
    if (text == NULL) {
        return (int64_t)0;
    }
    return (int64_t)strlen(text);
}
"#;
    let runtime = c_source::read_source(source, Question::Costs);
    let answer = |name: &str| {
        let function = runtime.get(name).expect("a function");
        let reasons = function.costs.unknown.iter().map(ToString::to_string);
        if function.costs.operations.contains_key(&Operation::Allocate) {
            "possible".to_string()
        } else if !function.costs.unknown.is_empty() {
            format!("unknown ({})", reasons.collect::<Vec<_>>().join(", "))
        } else if !function.calls_back.is_empty() {
            "the trace needs the routine".to_string()
        } else {
            "absent".to_string()
        }
    };
    for (name, expected) in [
        ("behind_a_helper", "possible"),
        ("behind_a_macro", "possible"),
        ("behind_another_name", "possible"),
        ("behind_a_table", "possible"),
        ("behind_a_parameter", "unknown (runtime: make)"),
        ("behind_a_star", "unknown (runtime: make)"),
        ("behind_a_variable", "unknown (runtime: make)"),
        ("behind_a_field", "unknown (runtime: make)"),
        ("behind_a_cast", "unknown (runtime: raw)"),
        ("behind_an_index", "unknown (runtime: table)"),
        ("behind_a_routine", "the trace needs the routine"),
        ("in_the_library", "unknown (library: fopen)"),
        ("after_a_space", "unknown (library: fopen)"),
        ("in_a_missing_function", "unknown (runtime: aic_rt_missing)"),
        ("nothing", "absent"),
    ] {
        assert_eq!(answer(name), expected, "{name}");
    }
}

/// The functions of the runtime that only read stay free of costs, and those that open
/// a file or start a thread do not.
#[test]
fn a_function_of_the_runtime_that_calls_the_system_is_unknown() {
    let runtime = cost::runtime();
    let costs = |name: &str| &runtime.get(name).expect("a function").costs;
    for name in ["aic_rt_string_hash", "aic_rt_map_text_hash"] {
        assert!(costs(name).is_empty(), "{name}: {:?}", costs(name));
    }
    // A word of the language is no call.
    let keyword = Unknown::Library("_Alignas".to_string());
    for name in ["aic_rt_conc_send_value", "aic_rt_conc_recv_value"] {
        assert!(!costs(name).unknown.contains(&keyword), "{name}");
    }
    for (name, function) in [
        ("aic_rt_fs_read_text", "fopen"),
        ("aic_rt_conc_spawn_fn", "pthread_create"),
        ("aic_rt_net_tcp_connect", "getaddrinfo"),
    ] {
        let reason = Unknown::Library(function.to_string());
        assert!(
            costs(name).unknown.contains(&reason),
            "{name}: {:?}",
            costs(name)
        );
    }
}

/// Which functions of the runtime can panic, for `#[no_panic]`.
#[test]
fn the_c_source_says_which_functions_can_panic() {
    let source = r#"
void aic_rt_panic(const char* ptr, int64_t len) {
    aic_rt_missing_too();
}
static void aic_rt_string_runtime_panic(const char* api) {
    aic_rt_panic(api, 1);
}
static void aic_rt_out_of_memory(size_t count, size_t size) {
    aic_rt_missing_too();
}
int aic_rt_catch(AicRtBodyFn run, void* value) {
    run(value);
    return 0;
}
void direct(void) {
    aic_rt_panic("a panic", 7, 7, 0, 0, NULL);
}
void behind_a_helper(int64_t value) {
    if (value < 0) {
        direct();
    }
}
void about_a_text(void) {
    aic_rt_string_runtime_panic("api", "INVALID_INPUT", "a-new-reason");
}
void with_broken_memory(const char* text) {
    if (text == NULL) { aic_rt_string_runtime_panic("api", "INVALID_INPUT", "invalid-string-slice"); }
}
void* without_memory(size_t size) {
    aic_rt_out_of_memory(1, size);
}
void behind_a_boundary(void* value) {
    (void)aic_rt_catch(direct, value);
}
void beside_a_boundary(void* value) {
    (void)aic_rt_catch(direct, value);
    direct();
}
void in_the_library(const char* path) {
    fopen(path, "r");
}
void in_a_missing_function(void) {
    aic_rt_missing();
}
"#;
    let answers = |question: Question| {
        let runtime = c_source::read_source(source, question);
        let answer = move |name: &str| {
            let costs = &runtime.get(name).expect("a function").costs;
            assert!(costs.operations.keys().all(|it| *it == Operation::Panic));
            match (costs.operations.is_empty(), costs.unknown.is_empty()) {
                (false, _) => "panics",
                (true, false) => "unknown",
                (true, true) => "absent",
            }
        };
        answer
    };
    let (panics, caught) = (answers(Question::Panics), answers(Question::CaughtPanics));
    for (name, expected, with_caught) in [
        ("direct", "panics", "panics"),
        ("behind_a_helper", "panics", "panics"),
        ("about_a_text", "panics", "panics"),
        ("with_broken_memory", "absent", "absent"),
        ("without_memory", "absent", "absent"),
        ("behind_a_boundary", "absent", "panics"),
        ("beside_a_boundary", "panics", "panics"),
        ("in_the_library", "absent", "absent"),
        ("in_a_missing_function", "unknown", "unknown"),
    ] {
        assert_eq!(panics(name), expected, "{name}");
        assert_eq!(caught(name), with_caught, "{name}");
    }
    // Only a value of another type than a byte gives this one a reason to panic.
    let read = c_source::read(Question::Panics);
    let can_panic = |costs: &Costs| costs.operations.contains_key(&Operation::Panic);
    assert!(can_panic(
        &read
            .get("aic_rt_bytes_from_byte_values")
            .expect("a function")
            .costs
    ));
    assert!(!can_panic(
        &read.get("aic_rt_string_concat").expect("a function").costs
    ));
}

#[test]
fn the_tables_for_the_runtime_are_up_to_date() {
    assert_eq!(c_source::out_of_date(), Vec::<String>::new());
    assert_eq!(unknown_callbacks(cost::runtime()), Vec::<String>::new());
}

/// The build script writes the table, and the compiler reads it.
#[test]
fn the_compiler_has_what_the_c_source_says() {
    let read = c_source::read(Question::Costs);
    assert_eq!(*cost::runtime(), read);
    assert!(read.nested_releases > 0);
    for (name, nests) in [
        ("aic_rt_release", true),
        ("aic_rt_vec_release", true),
        ("aic_rt_box_release", true),
        ("aic_rt_string_concat", false),
        ("aic_rt_string_hash", false),
    ] {
        let function = read.get(name).expect("a function");
        assert_eq!(function.nests_releases, nests, "{name}");
    }
}

/// Set `LIYANA_BLESS=1` to write the expected files.
#[test]
fn each_case_has_the_expected_operations() {
    let runtime = cost::runtime();
    let bless = std::env::var_os("LIYANA_BLESS").is_some();
    for case in cases() {
        let text = trace_of(&case, ArtifactKind::Exe, runtime).text();
        let expected = case.with_extension("txt");
        if bless {
            fs::write(&expected, &text).expect("write the expected file");
        }
        let expected = fs::read_to_string(&expected)
            .unwrap_or_else(|_| panic!("no file {}", expected.display()));
        assert_eq!(
            text,
            expected,
            "the operations of {} changed",
            case.display()
        );
    }
}

/// Without any one of its events, a trace is not the expected one.
#[test]
fn a_missing_event_fails_the_comparison() {
    let runtime = cost::runtime();
    for case in cases() {
        let mut traced = trace_of(&case, ArtifactKind::Exe, runtime);
        let whole = traced.text();
        let file = traced.compiled.front.file.clone();
        for index in 0..traced.trace.events.len() {
            let event = traced.trace.events.remove(index);
            if event.place.is_none() || same_file(&event.source.file, &file) {
                assert_ne!(traced.text(), whole, "{}: {event:?}", case.display());
            }
            traced.trace.events.insert(index, event);
        }
    }
}

/// Counts the calls in the text without the reader of the trace.
#[test]
fn the_trace_has_each_call_that_counts_or_allocates() {
    let runtime = cost::runtime();
    let calls = [
        "@aic_mem_retain(",
        "@aic_mem_release(",
        "@aic_mem_release_box(",
        "@aic_mem_release_ordered(",
        "@aic_rt_box_alloc(",
        "@aic_rt_heap_alloc(",
        "@aic_rt_string_concat(",
        "@aic_rt_string_format(",
        "@aic_rt_vec_of(",
        "@aic_rt_vec_push_counted(",
    ];
    for case in cases() {
        let traced = trace_of(&case, ArtifactKind::Exe, runtime);
        let mut in_text = 0;
        let mut is_counted = false;
        for line in traced.compiled.llvm.lines() {
            if line.starts_with("define ") {
                let name = line
                    .split('@')
                    .nth(1)
                    .and_then(|rest| rest.split('(').next());
                let reachable = traced.module.reachable(["main"]);
                is_counted =
                    line.contains("!dbg") && name.is_some_and(|name| reachable.contains(name));
            } else if is_counted && line.contains(" call ")
                || line.trim_start().starts_with("call ") && is_counted
            {
                in_text += calls.iter().filter(|call| line.contains(*call)).count();
            }
        }
        let in_trace = traced
            .trace
            .events
            .iter()
            .filter(|event| event.place.is_some())
            .filter(|event| calls.contains(&format!("@{}(", event.callee).as_str()))
            .count();
        assert!(
            in_text > 0 || case.ends_with("panics.aic"),
            "{}",
            case.display()
        );
        assert_eq!(in_trace, in_text, "{}", case.display());
    }
}

#[test]
fn text_that_grows_is_allocated_and_copied_without_a_share() {
    let runtime = cost::runtime();
    let traced = trace_of(
        &Path::new(CASES).join("growing_text.aic"),
        ArtifactKind::Exe,
        runtime,
    );
    let kept = &traced.compiled.front.ir.ownership.data.kept;
    assert!(kept
        .iter()
        .filter(|kept| kept.module.is_none())
        .all(|kept| kept.share.is_none()));
    // `text + "-"` asks for memory when the text has no room, and `add` asks each time.
    let allocates = |function: &str, always: bool| {
        traced.trace.events.iter().any(|event| {
            event.source.function == function
                && event.costs.operations.get(&Operation::Allocate) == Some(&always)
        })
    };
    assert!(allocates("line", false) && !allocates("line", true));
    assert!(allocates("add", true));
    for function in ["line", "add"] {
        let operations = traced.costs_of(function).operations;
        assert!(operations.contains_key(&Operation::Copy));
        let grows = operations.contains_key(&Operation::Reallocate);
        assert_eq!(grows, function == "line");
    }
    assert!(traced.trace.events.iter().any(|event| {
        event.source.function == "hidden" && event.in_loop && !event.calls.is_empty()
    }));
}

/// Arithmetic can panic, and that costs nothing. The text of a panic is made
/// before the panic starts.
#[test]
fn a_panic_is_not_counted_but_its_text_is() {
    let runtime = cost::runtime();
    let traced = trace_of(
        &Path::new(CASES).join("panics.aic"),
        ArtifactKind::Exe,
        runtime,
    );
    assert_eq!(traced.costs_of("next"), Costs::default());
    let checked = traced.costs_of("checked");
    assert!(checked.operations.contains_key(&Operation::Allocate));
}

/// C code can call the functions of a library, so they own their parameters.
#[test]
fn a_function_of_a_library_releases_what_a_function_of_a_program_borrows() {
    let runtime = cost::runtime();
    let case = Path::new(CASES).join("repeated_read.aic");
    let in_program = trace_of(&case, ArtifactKind::Exe, runtime).costs_of("total");
    let in_library = trace_of(&case, ArtifactKind::Obj, runtime).costs_of("total");
    assert_eq!(in_program, Costs::default());
    assert!(in_library.operations.contains_key(&Operation::Release));
}

/// The decision record names everything that the trace can say.
#[test]
fn the_decision_record_has_each_name() {
    let record = fs::read_to_string("docs/adr/0004-cost-model.md").expect("read the record");
    let operations = [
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
    let origins = [
        Origin::Source,
        Origin::ScopeEnd,
        Origin::Entry,
        Origin::AsyncFrame,
        Origin::Wrapper,
    ];
    let reasons = [
        Unknown::FunctionValue,
        Unknown::Contents,
        Unknown::Extern(String::new()),
        Unknown::Library(String::new()),
        Unknown::Runtime(String::new()),
        Unknown::Host,
        Unknown::NoInstance,
    ];
    let names = operations
        .iter()
        .map(|operation| operation.name())
        .chain(origins.iter().map(|origin| origin.name()))
        .chain(reasons.iter().map(|reason| reason.name()));
    for name in names {
        assert!(
            record.contains(&format!("| `{name}` |")),
            "no row for `{name}`"
        );
    }
}

/// Every program below `folder` that compiles on its own.
fn programs(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).expect("read a folder") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            programs(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "aic") {
            out.push(path);
        }
    }
}

/// Where the shares of a function and the second owners in its code differ.
#[derive(Default)]
struct Comparison {
    /// The shares by what became of them, with their places.
    shares: BTreeMap<&'static str, BTreeSet<String>>,
    /// The second owners in the code: with a share, and without one.
    retains: BTreeMap<&'static str, BTreeSet<String>>,
}

impl Comparison {
    fn add(&mut self, traced: &Traced, of_std: bool) {
        let sites = Sites::read(&traced.compiled.front);
        let here = std::env::current_dir().expect("the current folder");
        for (file, site) in &sites.files {
            let short = Path::new(file)
                .strip_prefix(&here)
                .unwrap_or(Path::new(file));
            if short.starts_with("std") != of_std {
                continue;
            }
            let short = short.display();
            let events = sites
                .events(&traced.trace, file)
                .unwrap_or_else(|problem| panic!("{problem}"));
            let mut with_share: BTreeSet<Place> = BTreeSet::new();
            for kept in &traced.compiled.front.ir.ownership.data.kept {
                if kept.share.is_none() || !same_file(&kept.file, file) {
                    continue;
                }
                // The report names the function around a closure.
                let of_function: Vec<&Event> = events
                    .iter()
                    .filter(|event| {
                        [kept.function.as_str(), "closure"]
                            .contains(&event.source.function.as_str())
                    })
                    .collect();
                let owners = second_owners(kept, site, &of_function);
                with_share.extend(owners.iter().filter_map(|event| event.place));
                let has_code = traced.module.functions.iter().any(|(symbol, code)| {
                    traced.trace.functions.contains_key(symbol)
                        && code
                            .source
                            .as_ref()
                            .is_some_and(|source| source.function == kept.function)
                });
                let result = if !owners.is_empty() {
                    "a retain"
                } else if !has_code {
                    "no use of the function"
                } else {
                    "code and no retain"
                };
                let (line, column) = site.place(kept.span.start);
                self.shares.entry(result).or_default().insert(format!(
                    "{short}:{line}:{column} {} {} : {} {:?} {}",
                    kept.function,
                    kept.value,
                    kept.ty,
                    kept.keeper,
                    kept.share.expect("a share").reason.name()
                ));
            }
            for event in events.iter().filter(|event| is_second_owner(event)) {
                let place = event.place.expect("a place");
                let result = if with_share.contains(&place) {
                    "a share"
                } else {
                    "no share"
                };
                self.retains.entry(result).or_default().insert(format!(
                    "{short}:{}:{} {} {}",
                    place.0,
                    place.1,
                    event.source.function,
                    event.origin.name()
                ));
            }
        }
    }
}

/// Prints the numbers of the decision record, for the examples and for the parts of
/// `std` that they use. Run it with `--ignored --nocapture`.
#[test]
#[ignore = "a report about all examples, for the decision record"]
fn compare_the_shares_with_the_code_of_the_examples() {
    let runtime = cost::runtime();
    let mut files = Vec::new();
    programs(Path::new("examples"), &mut files);
    files.sort();
    let next = AtomicUsize::new(0);
    let work = || {
        let mut part = (0, [Comparison::default(), Comparison::default()]);
        while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
            // Many files show an error, or are a part of a program.
            let Ok(compiled) = compile(file, ArtifactKind::Exe) else {
                continue;
            };
            if compiled.front.resolution.entry_main().is_none() {
                continue;
            }
            let traced = trace_of_compiled(compiled, ArtifactKind::Exe, runtime);
            part.0 += 1;
            part.1[0].add(&traced, false);
            part.1[1].add(&traced, true);
        }
        part
    };
    let parts: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4).map(|_| scope.spawn(work)).collect();
        workers
            .into_iter()
            .map(|worker| worker.join().expect("a part"))
            .collect()
    });
    let mut whole = [Comparison::default(), Comparison::default()];
    let mut programs = 0;
    for (count, comparisons) in parts {
        programs += count;
        for (whole, part) in whole.iter_mut().zip(comparisons) {
            for (result, places) in part.shares {
                whole.shares.entry(result).or_default().extend(places);
            }
            for (result, places) in part.retains {
                whole.retains.entry(result).or_default().extend(places);
            }
        }
    }
    // A function of `std` has code in some programs, and in each instance other code.
    for comparison in &mut whole {
        let tables = [&mut comparison.shares, &mut comparison.retains];
        for table in tables {
            let mut seen = BTreeSet::new();
            for places in table.values_mut() {
                places.retain(|place| seen.insert(place.clone()));
            }
        }
    }
    println!("{programs} programs");
    for (scope, comparison) in ["examples", "std"].iter().zip(&whole) {
        let tables = [
            ("shares", &comparison.shares),
            ("retains", &comparison.retains),
        ];
        for (name, table) in tables {
            for (result, places) in table {
                println!("{scope}: {} {name} with {result}", places.len());
                for place in places {
                    println!("  {place}");
                }
            }
        }
    }
}
