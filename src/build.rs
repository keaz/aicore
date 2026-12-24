//! Puts the files of `std/` into the compiler, so that `aic setup` can install
//! the standard library that belongs to it (see `src/toolchain.rs`).

use std::path::Path;
use std::{env, fs, io};

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=std");
    let root = Path::new(&env::var("CARGO_MANIFEST_DIR").expect("set by cargo")).join("std");
    let mut names = Vec::new();
    for entry in fs::read_dir(&root)? {
        let name = entry?.file_name().into_string().expect("name in UTF-8");
        if name.ends_with(".aic") {
            names.push(name);
        }
    }
    names.sort();
    let files = names.iter();
    let files = files.map(|name| format!("    ({name:?}, include_str!({:?})),\n", root.join(name)));
    let files: String = files.collect();
    let out = Path::new(&env::var("OUT_DIR").expect("set by cargo")).join("std_files.rs");
    fs::write(out, format!("&[\n{files}]\n"))
}
