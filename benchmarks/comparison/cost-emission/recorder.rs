// This file is compiled only into the temporary experiment in trial.py.
// Facts are collected at final emission, after layout and tail-call rewrites.
// The generator's instructions are strings. Decode each once as it goes out,
// retaining offsets into the normal LLVM buffer for the two downstream readers.
use super::*;
use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::time::Instant;

thread_local! {
    static MODE: Cell<Mode> = const { Cell::new(Mode::Off) };
    static READY: RefCell<Option<Module>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    Reader,
    Compare,
    Trial,
    Mismatch,
}

pub(crate) struct Run;

// The guard scopes a measurement to one lowering, including error returns.
pub(crate) fn begin() -> Run {
    let mode = match std::env::var("LIYANA_COST_PROBE").as_deref() {
        Ok("compare") => Mode::Compare,
        Ok("mismatch") => Mode::Mismatch,
        Ok("trial") => Mode::Trial,
        Ok("reader") => Mode::Reader,
        _ => Mode::Off,
    };
    assert!(MODE.replace(mode) == Mode::Off);
    Run
}

impl Drop for Run {
    fn drop(&mut self) {
        MODE.set(Mode::Off);
        READY.take();
    }
}

pub(crate) fn phase<T>(name: &str, work: impl FnOnce() -> T) -> T {
    if MODE.get() == Mode::Off || std::env::var_os("LIYANA_COST_PHASES").is_none() {
        return work();
    }
    let start = Instant::now();
    let result = work();
    eprintln!("PROBE time {name} {}", start.elapsed().as_nanos());
    result
}

pub(crate) fn read(text: &str) -> Module {
    let Some(mut recorded) = READY.take() else {
        return Module::read(text);
    };
    if MODE.get() == Mode::Trial {
        return recorded;
    }
    let original = Module::read(text);
    if MODE.get() == Mode::Mismatch {
        recorded
            .declared
            .insert("probe_metadata".into(), "i64 ()".into());
    }
    // Compare every field, including offsets, labels, call targets, constants,
    // addresses taken in arguments, parameter names and proof markers.
    if original == recorded {
        eprintln!("PROBE parity same");
        recorded
    } else {
        eprintln!("PROBE parity fallback");
        original
    }
}

#[derive(Default)]
pub(crate) struct Recorder {
    nodes: Nodes,
    module: Module,
    current: Option<Definition>,
    deferred: usize,
}

#[derive(Default)]
struct Definition {
    name: String,
    function: Function,
    labels: BTreeMap<String, usize>,
    edges: Vec<(usize, Range<usize>)>,
    skip: bool,
    instruction: bool,
    proved: bool,
}

impl Recorder {
    pub(crate) fn new() -> Option<Self> {
        matches!(MODE.get(), Mode::Trial | Mode::Compare | Mode::Mismatch).then(Self::default)
    }

    pub(crate) fn source(&mut self, scope: usize, function: String, file: String, line: u64) {
        self.nodes.sources.insert(
            scope,
            Source {
                function,
                file,
                line: line as usize,
            },
        );
    }

    pub(crate) fn place(&mut self, id: usize, line: u64, column: u64) {
        self.nodes
            .places
            .insert(id, (line as usize, column as usize));
    }

    pub(crate) fn prefix(&mut self, text: &str) {
        // Declarations and vtable constants precede the queued function lines.
        self.module = Module::read(text);
    }

    pub(crate) fn emit(&mut self, text: &str, start: usize) {
        for raw in text[start..].lines() {
            if let Some(header) = raw.strip_prefix("define ") {
                let offset = position(text, raw) + raw.len();
                let mut item = Definition {
                    name: names(raw).swap_remove(0),
                    function: Function {
                        body: offset..offset,
                        source: debug_node(raw).and_then(|id| self.nodes.sources.get(&id).cloned()),
                        blocks: vec![Block::default()],
                        ..Function::default()
                    },
                    ..Definition::default()
                };
                if let Some((ty, parameters)) = head(header) {
                    item.function.ty = ty;
                    item.function.parameters = parameters;
                }
                assert!(self.current.replace(item).is_none());
                continue;
            }
            if raw == "}" {
                let Some(mut item) = self.current.take() else {
                    continue;
                };
                // Forward edges become block numbers only after the last label.
                for (from, label) in item.edges {
                    if let Some(&to) = item.labels.get(&text[label]) {
                        item.function.blocks[from].next.push(to);
                    }
                }
                self.module.functions.insert(item.name, item.function);
                continue;
            }
            let Some(item) = self.current.as_mut() else {
                continue;
            };
            let f = &mut item.function;
            f.body.end = position(text, raw) + raw.len();
            let line = raw.trim_end();
            if let Some(label) = line
                .strip_suffix(':')
                .filter(|_| !line.starts_with([' ', ';']))
            {
                if f.blocks.len() > 1 || item.instruction {
                    f.blocks.push(Block::default());
                }
                let label = label.trim_matches('"');
                item.labels.insert(label.into(), f.blocks.len() - 1);
                item.skip = label.starts_with(PUT_OFF_LABEL);
                item.instruction = false;
                item.proved = false;
                continue;
            }
            let line = line.trim_start();
            if line.starts_with(';') {
                continue;
            }
            item.instruction = true;
            let at = f.blocks.len() - 1;
            let block = &mut f.blocks[at];
            let refs = names(line);
            if refs.first().is_some_and(|n| **n == PROVED_CALL[1..]) {
                item.proved |= line.starts_with("store i64 1,");
                f.takes_proof |= line.starts_with("store i64 0,");
            }
            if let Some(mut call) = Call::read(line, &self.nodes, text) {
                let runtime = matches!(&call.callee, Callee::Name(n)
                    if n.starts_with("aic_rt_") || n.starts_with("llvm."));
                call.is_proved = item.proved && !runtime;
                item.proved &= runtime;
                f.addresses.extend(call.arguments.iter().cloned());
                if item.skip {
                    // An outer release already includes this deferred work.
                    self.deferred += 1;
                } else {
                    block.calls.push(call);
                }
            } else {
                f.addresses.extend(refs.iter().cloned());
            }
            f.mentions.extend(refs);
            if line.starts_with("ret ") {
                block.returns = true;
            } else if line.contains("label %") {
                for rest in line.split("label %").skip(1) {
                    let end = rest.find([',', ' ', ']']).unwrap_or(rest.len());
                    let label = rest[..end].trim_matches('"');
                    let first = position(text, label);
                    item.edges.push((at, first..first + label.len()));
                }
            }
        }
    }
}

// Count occupied payload, with capacities of strings and vectors and in-line
// elements of maps. Map nodes, padding between allocations and allocator
// bookkeeping are excluded. RSS is measured independently by the caller.
fn strings(items: &[String]) -> usize {
    items.iter().map(String::capacity).sum::<usize>()
}

fn list(items: &Vec<String>) -> usize {
    items.capacity() * size_of::<String>() + strings(items)
}

fn source_bytes(s: &Source) -> usize {
    s.file.capacity() + s.function.capacity()
}

fn entries(values: &BTreeSet<String>) -> usize {
    values
        .iter()
        .map(|s| size_of::<String>() + s.capacity())
        .sum()
}

fn module_bytes(module: &Module) -> usize {
    let mut bytes = size_of::<Module>() + entries(&module.tables);
    for (name, ty) in &module.declared {
        bytes += 2 * size_of::<String>() + name.capacity() + ty.capacity();
    }
    for (name, items) in &module.constants {
        bytes += size_of::<String>() + name.capacity() + size_of::<Vec<String>>() + list(items);
    }
    for (name, f) in &module.functions {
        bytes += size_of::<String>() + name.capacity() + size_of::<Function>();
        bytes += f.source.as_ref().map_or(0, source_bytes);
        bytes += f.ty.capacity() + list(&f.parameters);
        bytes += entries(&f.mentions) + entries(&f.addresses);
        bytes += f.blocks.capacity() * size_of::<Block>();
        for b in &f.blocks {
            bytes +=
                b.calls.capacity() * size_of::<Call>() + b.next.capacity() * size_of::<usize>();
            for call in &b.calls {
                bytes += list(&call.arguments);
                if let Callee::Name(name) = &call.callee {
                    bytes += name.capacity();
                }
            }
        }
    }
    bytes
}

fn node_bytes(n: &Nodes) -> usize {
    size_of::<Nodes>()
        + n.places.len() * size_of::<(usize, Place)>()
        + n.sources.len() * size_of::<(usize, Source)>()
        + n.sources.values().map(source_bytes).sum::<usize>()
}

fn counting() -> bool {
    MODE.get() != Mode::Off && std::env::var_os("LIYANA_COST_COUNTS").is_some()
}

pub(super) fn read_buffers(module: &Module, nodes: &Nodes) {
    if counting() && MODE.get() == Mode::Reader {
        eprintln!("PROBE bytes read_module {}", module_bytes(module));
        eprintln!("PROBE bytes read_mapping {}", node_bytes(nodes));
    }
}

pub(crate) fn finish(
    recorder: Option<Recorder>,
    text: &String,
    out: &Vec<String>,
    globals: &Vec<String>,
    nodes: Option<&Vec<String>>,
) {
    if counting() {
        eprintln!("PROBE bytes text {}", text.capacity());
        eprintln!("PROBE bytes lines {}", list(out) + list(globals));
        eprintln!("PROBE bytes metadata {}", nodes.map_or(0, list));
    }
    if let Some(record) = recorder {
        assert!(record.current.is_none());
        let module = record.module;
        if counting() {
            eprintln!("PROBE bytes emitted_module {}", module_bytes(&module));
            eprintln!("PROBE bytes emitted_mapping {}", node_bytes(&record.nodes));
            let mut blocks = 0;
            let mut edges = 0;
            let mut calls = 0;
            let mut mapped = 0;
            let mut indirect = 0;
            let mut proofs = 0;
            for b in module.functions.values().flat_map(|f| &f.blocks) {
                blocks += 1;
                edges += b.next.len();
                calls += b.calls.len();
                for call in &b.calls {
                    mapped += usize::from(call.place.is_some());
                    indirect += usize::from(matches!(call.callee, Callee::Pointer));
                    proofs += usize::from(call.is_proved);
                }
            }
            let functions = module.functions.len();
            let deferred = record.deferred;
            for (key, n) in [
                ("functions", functions),
                ("blocks", blocks),
                ("edges", edges),
                ("calls", calls),
                ("mapped", mapped),
                ("indirect", indirect),
                ("deferred", deferred),
                ("proofs", proofs),
            ] {
                eprintln!("PROBE facts {key} {n}");
            }
        }
        assert!(READY.replace(Some(module)).is_none());
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proofs_forward_edges_and_deferred_releases_survive_emission() {
        let prelude =
            format!("{PROVED_CALL} = internal global i64 0\ndeclare void @aic_rt_retain()\n");
        let body = format!(
            "define void @outer(i1 %do_it) {{
entry:
  store i64 1, i64* {PROVED_CALL}
  call void @aic_rt_retain()
  call void @inner()
  call void @inner()
  br i1 %do_it, label %{PUT_OFF_LABEL}_1, label %exit
{PUT_OFF_LABEL}_1:
  call void @release()
  br label %exit
exit:
  ret void
}}
define void @inner() {{
  store i64 0, i64* {PROVED_CALL}
  ret void
}}
"
        );
        let mut recorder = Recorder::default();
        let mut text = prelude;
        recorder.prefix(&text);
        // Exercise both a multi-line emission and the ordinary append path.
        for group in body.split_inclusive("}\n") {
            let start = text.len();
            text.push_str(group);
            recorder.emit(&text, start);
        }
        assert_eq!(recorder.module, Module::read(&text));
        assert_eq!(recorder.deferred, 1);
        let blocks = &recorder.module.functions["outer"].blocks;
        assert_eq!(blocks[0].next, [1, 2]);
        assert_eq!(blocks[1].next, [2]);
        assert!(blocks[1].calls.is_empty());
        assert!(blocks[2].returns);
        assert_eq!(
            blocks[0]
                .calls
                .iter()
                .map(|c| c.is_proved)
                .collect::<Vec<_>>(),
            [false, true, false]
        );
        assert!(recorder.module.functions["inner"].takes_proof);
    }

    #[test]
    fn disagreement_uses_the_reader_and_the_next_run_is_empty() {
        let text = "declare void @take(i8*)\n";
        let reader = Module::read(text);
        {
            let _run = Run;
            MODE.set(Mode::Compare);
            READY.set(Some(Module::default()));
            assert_eq!(read(text), reader);
            assert!(READY.take().is_none());
            // A lowering that returns before consuming the facts.
            READY.set(Some(reader));
        }
        assert!(MODE.get() == Mode::Off);
        assert!(READY.take().is_none());
        assert!(Recorder::new().is_none());
        assert!(read("").declared.is_empty());
    }
}
