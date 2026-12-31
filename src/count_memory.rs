//! `--count-memory`: a program that counts its memory operations and writes a report.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::codegen::{code_fingerprint, ArtifactKind, CountedCode, CountedFile, OptimizationLevel};
use crate::driver::FrontendOutput;
use crate::project_root::{find_project_root, project_dir, shown_path};
use crate::source_files::name_of_module;

/// The variable that tells a program where its report goes.
pub const OUTPUT_VARIABLE: &str = "LIYANA_COUNT_MEMORY_OUTPUT";

/// Where the report of a built program goes when the variable is not set.
pub const DEFAULT_OUTPUT: &str = "memory-counts.json";

/// The settings of a build that counts.
pub struct CountedBuild<'a> {
    pub front: &'a FrontendOutput,
    pub input: &'a Path,
    pub artifact: ArtifactKind,
    pub target: &'a str,
    pub opt_level: OptimizationLevel,
    pub count_every_copy: bool,
    pub default_output: Option<&'a str>,
}

impl CountedBuild<'_> {
    /// The generated code of a program that counts. `llvm_ir` has debug information.
    pub fn instrument(&self, llvm_ir: &str) -> anyhow::Result<String> {
        let profile = match self.artifact {
            ArtifactKind::Exe => "program",
            ArtifactKind::Obj | ArtifactKind::Lib => "library",
        };
        let build = json!({
            "input": self.input.to_string_lossy(),
            "input_fingerprint": input_fingerprint(self.front)?,
            "code_fingerprint": code_fingerprint(llvm_ir),
            "compiler_version": env!("CARGO_PKG_VERSION"),
            "revision": revision(&find_project_root(self.input)),
            "target": self.target,
            "profile": profile,
            "opt_level": self.opt_level.of_observed_program().as_str(),
            "count_every_copy": self.count_every_copy,
        });
        let counted = CountedCode {
            llvm_ir,
            build: &build,
            output: self.default_output,
            files: &files_of(self.front, self.input)?,
        };
        Ok(counted.llvm_ir())
    }
}

/// The generated code of a test program that counts. Its report is only for `liyana test`, so
/// it does not say what was built.
pub(crate) fn instrument_test(
    front: &FrontendOutput,
    input: &Path,
    llvm_ir: &str,
) -> anyhow::Result<String> {
    let counted = CountedCode {
        llvm_ir,
        build: &Value::Null,
        output: None,
        files: &files_of(front, input)?,
    };
    Ok(counted.llvm_ir())
}

/// The name of each source file in the report. It does not depend on the folders of this
/// computer.
fn files_of(
    front: &FrontendOutput,
    input: &Path,
) -> anyhow::Result<BTreeMap<PathBuf, CountedFile>> {
    let project = fs::canonicalize(project_dir(&find_project_root(input)))?;
    let entry_module = front.resolution.entry_module.as_deref().unwrap_or_default();
    let modules = front.module_files.iter();
    let modules = modules.map(|(module, file)| (module.as_str(), file));
    let files = modules.chain([(entry_module, &front.file)]);
    let files = files.map(|(module, file)| {
        let file = std::path::absolute(file)?;
        let path = match module.starts_with("std.") {
            true => name_of_module(module, &file),
            false => shown_path(&file, &project),
        };
        let module = module.to_string();
        Ok((file, CountedFile { module, path }))
    });
    files.collect()
}

/// Identifies the source of the program with all of its packages and `std`. It does not
/// depend on the folder that the source is in.
fn input_fingerprint(front: &FrontendOutput) -> anyhow::Result<String> {
    let entry = ("", &front.file);
    let modules = front.module_files.iter();
    let modules = modules.map(|(module, file)| (module.as_str(), file));
    let mut hasher = Sha256::new();
    for (module, file) in modules.chain([entry]) {
        let source = fs::read(file)?;
        hasher.update(format!("{module}\n{}\n", source.len()));
        hasher.update(source);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// The commit that is checked out in `folder`, if git knows one.
fn revision(folder: &Path) -> Option<String> {
    let mut git = Command::new("git");
    git.arg("-C").arg(folder).args(["rev-parse", "HEAD"]);
    let output = git.output().ok()?;
    let commit = String::from_utf8(output.stdout).ok()?.trim().to_string();
    let is_commit = commit.len() >= 40 && commit.bytes().all(|byte| byte.is_ascii_hexdigit());
    (output.status.success() && is_commit).then_some(commit)
}

/// Says why the report of a program that has ended cannot be trusted, if it cannot.
pub fn problem_of_report(path: &Path) -> Option<String> {
    let shown = path.display();
    let report = match fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes),
        Err(error) => return Some(format!("there are no memory counts in {shown}: {error}")),
    };
    let report = match report {
        Ok(report) => report,
        Err(error) => return Some(format!("the memory counts in {shown} are damaged: {error}")),
    };
    if report["complete"] == true {
        return None;
    }
    let reasons = report["incomplete_reasons"].as_array();
    let reasons = reasons.into_iter().flatten().filter_map(Value::as_str);
    let reasons = reasons.collect::<Vec<_>>().join(", ");
    Some(format!(
        "the memory counts in {shown} are not complete: {reasons}"
    ))
}
