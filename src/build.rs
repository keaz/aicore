//! Puts the files of `std/` into the compiler, so that it can install the
//! standard library that belongs to it, the path of the build folder, so that
//! it knows whether it is installed (see `src/toolchain.rs`), and tables with
//! what the functions of the runtime cost and which panics leave them (see
//! `src/cost/runtime.rs`).

use std::path::{Path, PathBuf};
use std::{env, fs, io};

use c_source::Question;

#[allow(dead_code)]
#[path = "cost/c_source.rs"]
mod c_source;
#[allow(dead_code)]
#[path = "cost/model.rs"]
mod model;
#[allow(dead_code)]
#[path = "cost/runtime.rs"]
mod runtime;

fn main() -> io::Result<()> {
    let folder = |name: &str| PathBuf::from(env::var(name).expect("set by cargo"));
    let root = folder("CARGO_MANIFEST_DIR").join("std");
    // The whole path: when two checkouts use one build folder, a relative one lets `cargo`
    // keep the compiler of the other checkout, which has the path of that one in it.
    println!("cargo:rerun-if-changed={}", root.display());
    let out = folder("OUT_DIR");
    let mut names = Vec::new();
    for entry in fs::read_dir(&root)? {
        let name = entry?.file_name().into_string().expect("name in UTF-8");
        // macOS writes files such as `._io.aic` on a drive with exFAT.
        if name.ends_with(".aic") && !name.starts_with('.') {
            names.push(name);
        }
    }
    names.sort();
    let files = names.iter();
    let files = files.map(|name| format!("    ({name:?}, include_str!({:?})),\n", root.join(name)));
    let files: String = files.collect();
    fs::write(out.join("std_files.rs"), format!("&[\n{files}]\n"))?;

    // The C files are a part of this program, so `cargo` runs it again after a change.
    for (name, question) in [
        ("runtime_costs.txt", Question::Costs),
        ("runtime_panics.txt", Question::Panics),
        ("runtime_caught_panics.txt", Question::CaughtPanics),
    ] {
        fs::write(out.join(name), c_source::read(question).to_text())?;
    }

    let target = env::var("TARGET").expect("set by cargo");
    let build_folder = build_folder(&out, &target).unwrap_or(&out);
    println!(
        "cargo:rustc-env=AIC_BUILD_FOLDER={}",
        build_folder.display()
    );
    Ok(())
}

/// The folder that has everything that `cargo` builds. `out` is a folder in
/// `<build folder>/debug/build/`, or in `<build folder>/<target>/debug/build/`
/// after `cargo build --target <target>`.
fn build_folder<'p>(out: &'p Path, target: &str) -> Option<&'p Path> {
    let build = out.ancestors().find(|it| it.ends_with("build"))?;
    let folder = build.parent()?.parent()?;
    match folder.ends_with(target) {
        true => folder.parent(),
        false => Some(folder),
    }
}
