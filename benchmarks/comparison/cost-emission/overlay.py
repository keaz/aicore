"""Build the cost experiment in a copy of the Rust crate, without changing the checkout."""
from pathlib import Path
import os
import re
import shutil
import subprocess


def prepare(repo: Path, scratch: Path) -> None:
    """Fail at the first changed hook. Never patch the original files."""
    scratch.mkdir()
    for name in ["Cargo.lock", "Cargo.toml"]:
        shutil.copyfile(repo / name, scratch / name)
    for name in ["src", "std", "docs"]:
        shutil.copytree(repo / name, scratch / name)
    src = scratch / "src"
    shutil.copyfile(Path(__file__).with_name("recorder.rs"), src / "cost/emission.rs")

    def hook(file, old, new, expected=1):
        path = src / (file + ".rs")
        text = path.read_text(encoding="utf-8")
        if text.count(old) != expected:
            raise ValueError(f"expected {expected} occurrences of {old!r} in {file}")
        path.write_text(text.replace(old, new), encoding="utf-8")

    # Preserve the compiler's reader, call decoder, trace and fixed point.
    reader = "cost/llvm"
    for derives, copies in [("Debug, Clone", 2), ("Debug, Clone, Default", 2), ("Debug, Default", 1)]:
        hook(reader, f"#[derive({derives})]", f"#[derive({derives}, PartialEq, Eq)]", copies)
    hook(reader, "use std::ops::Range;", 'use std::ops::Range;\npub(crate) mod emission { include!("emission.rs"); }')
    hook(reader, "let nodes = Nodes::read(text);",
         'let nodes = emission::phase("source_map", || Nodes::read(text));')
    hook(reader, "        module\n    }", "        emission::read_buffers(&module, &nodes);\n        module\n    }")
    hook("cost", "use llvm::Module;\n", "")
    hook("cost", "    let CodegenOutput {", "    let _run = llvm::emission::begin();\n    let CodegenOutput {")
    matches = re.findall(r"= (emit_llvm_of_sources\([^;]+\))\?;", (src / "cost.rs").read_text())
    if len(matches) != 1:
        raise ValueError("cost emitter changed")
    hook("cost", "= " + matches[0] + "?;", '= llvm::emission::phase("emit", || ' + matches[0] + ')?;')
    hook("cost", '|| Module::read(&text)', '|| llvm::emission::phase("parse", || llvm::emission::read(&text))')
    hook("cost", "let trace = Trace::read(&module, &text, runtime, Subject::Costs, is_whole);",
         'let trace = llvm::emission::phase("trace", || Trace::read(&module, &text, runtime, Subject::Costs, is_whole));')
    hook("cost", "Summaries::new(trace).with_instances(instances)",
         'llvm::emission::phase("summaries", || Summaries::new(trace).with_instances(instances))')

    # A no_panic verdict uses its own lowering, with executable proof marks.
    # It can fail before the ordinary cost report has a chance to run.
    panics = "cost/panics"
    hook(panics, "use super::llvm::Module;", "use super::llvm::emission;")
    calls = re.findall(r"let output = (emit_llvm_of_sources\([^;]+\))\?;", (src / "cost/panics.rs").read_text())
    if len(calls) != 1:
        raise ValueError("panic emitter changed")
    hook(panics, "let output = " + calls[0] + "?;",
         'let _run = emission::begin();\n    let output = emission::phase("emit", || ' + calls[0] + ')?;')
    hook(panics, "let module = Module::read(&text);",
         'let module = emission::phase("parse", || emission::read(&text));')
    hook(panics, "let trace = Trace::read(&module, &text, runtime, subject, is_whole);",
         'let trace = emission::phase("trace", || Trace::read(&module, &text, runtime, subject, is_whole));')
    hook(panics, "Summaries::new(trace).with_instances(instances.clone())",
         'emission::phase("summaries", || Summaries::new(trace).with_instances(instances.clone()))')

    # Record the original source properties before formatting metadata.
    debug = "codegen/debug_info"
    module = "crate::cost::llvm::emission"
    hook(debug, "    nodes: Vec<String>,",
         f"    pub(super) nodes: Vec<String>,\n    pub(super) recorder: Option<{module}::Recorder>,")
    hook(debug, "            locations: HashMap::new(),",
         f"            recorder: {module}::Recorder::new(),\n            locations: HashMap::new(),")
    hook(debug, "        Some(self.push_scope(file, line, head))", """        let id = self.push_scope(file, line, head);
        if let Some(recorder) = &mut self.recorder {
            let (folder, leaf) = folder_and_name(&path);
            let path = format!("{}/{}", escape_llvm_string(&folder), escape_llvm_string(&leaf));
            recorder.source(id, name, path, line);
        }
        Some(id)""")
    hook(debug, "        self.locations.insert(place, id);", """        if let Some(recorder) = &mut self.recorder {
            recorder.place(id, line, column);
        }
        self.locations.insert(place, id);""")

    # The final emitter also assigns linkage and can write more than one LLVM
    # line at a time. Positions in text are invalid before this point.
    core = "codegen/generator_core"
    hook(core, "debug.attach(&mut self.out);",
         f'{module}::phase("debug_attach", || debug.attach(&mut self.out));')
    hook(core, "debug.push_metadata(&mut text);",
         f'{module}::phase("debug_write", || debug.push_metadata(&mut text));')
    hook(core, "        super::reach::push_with_linkage(&self.out, &mut text);",
         f"""        let mut facts = self.debug.as_mut().and_then(|d| d.recorder.take());
        {module}::phase("write_code", || {{
            if let Some(r) = &mut facts {{ r.prefix(&text); }}
            super::reach::push_with_linkage(&self.out, &mut text, facts.as_mut());
        }});""")
    hook(core, "        text\n    }\n\n    pub(super) fn collect_fn_sigs",
         f"""        {module}::finish(facts, &text, &self.out, &self.globals,
            self.debug.as_ref().map(|d| &d.nodes));
        text
    }}

    pub(super) fn collect_fn_sigs""")
    reach = "codegen/reach"
    hook(reach, "fn push_with_linkage(lines: &[String], text: &mut String) {",
         f"fn push_with_linkage(lines: &[String], text: &mut String, mut facts: Option<&mut {module}::Recorder>) {{")
    hook(reach, '        let definition = line.strip_prefix("define ").filter(|rest| {',
         '        let start = text.len();\n        let definition = line.strip_prefix("define ").filter(|rest| {')
    hook(reach, "        is_visible = line == EXPORTED;",
         "        if let Some(r) = &mut facts { r.emit(text, start); }\n        is_visible = line == EXPORTED;")
    hook(reach, "push_with_linkage(&lines.map(str::to_string), &mut text);",
         "push_with_linkage(&lines.map(str::to_string), &mut text, None);")


def build(repo: Path, scratch: Path, target: Path) -> Path:
    prepare(repo, scratch)
    subprocess.run(["cargo", "build", "--bin", "liyana", "--locked", "--release"],
                   cwd=scratch, check=True, env=dict(os.environ, CARGO_TARGET_DIR=str(target)))
    return target / "release" / ("liyana.exe" if os.name == "nt" else "liyana")
