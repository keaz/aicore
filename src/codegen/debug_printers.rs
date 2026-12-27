//! The script that shows a `String`, a `Vec` and an enum in a debugger as the source has
//! them. A program with `--debug-info` has it in its debug information, so the script
//! fits to the layouts of this program.

use super::*;

const SCRIPT: &str = include_str!("debug_printers.py");

/// Python text in the program, in the numbers of gdb.
const PYTHON_TEXT: u8 = 4;

/// lldb looks for a script with the name of the program in the `.dSYM` of the program. It
/// is a module of Python, so these characters become `_`.
pub(super) fn write_for_lldb(program: &Path) -> anyhow::Result<()> {
    let Some(symbols) = debug_symbols_of(program) else {
        return Ok(());
    };
    let name = program.file_name().unwrap_or_default().to_string_lossy();
    let folder = symbols.with_file_name("../Python");
    fs::create_dir_all(&folder)
        .with_context(|| format!("failed to create {}", folder.display()))?;
    let path = folder.join(format!("{}.py", name.replace([' ', '.', '-'], "_")));
    fs::write(&path, SCRIPT).with_context(|| format!("failed to write {}", path.display()))
}

/// The lines for a module of LLVM that put the script into the section of gdb. The program
/// does not load this section when it runs.
pub(super) fn section_for_gdb() -> String {
    let mut lines = vec![
        r#".pushsection ".debug_gdb_scripts", "MS",%progbits,1"#.to_string(),
        format!(".byte {PYTHON_TEXT}"),
        r#".ascii "aicore\n""#.to_string(),
    ];
    for line in SCRIPT.lines() {
        let text = line.replace('\\', r"\\").replace('"', r#"\""#);
        lines.push(format!(r#".ascii "{text}\n""#));
    }
    lines.extend([".byte 0".to_string(), ".popsection".to_string()]);
    let lines = lines.iter().map(|line| {
        let line = line.replace('\\', r"\5C").replace('"', r"\22");
        format!("module asm \"{line}\"\n")
    });
    lines.collect()
}
