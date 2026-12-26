//! Functions of the C runtime give the same results as the ones that they replaced (#571).
//! `tests/runtime/compare_old.c` has the old functions and the comparison.

use std::path::Path;
use std::process::Command;

use tempfile::tempdir;

#[test]
fn faster_functions_give_the_old_results() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = tempdir().expect("tempdir");
    let runtime: String = (1..=5)
        .map(|part| root.join(format!("src/codegen/runtime/part0{part}.c")))
        .map(|file| std::fs::read_to_string(file).expect("read the runtime"))
        .collect();
    std::fs::write(dir.path().join("runtime.c"), runtime).expect("write the runtime");

    let program = dir.path().join("compare");
    let build = Command::new("clang")
        .args(["-std=c11", "-O1", "-g", "-w", "-fno-sanitize-recover=all"])
        .arg("-fsanitize=address,undefined")
        .arg("-I")
        .arg(dir.path())
        .arg(root.join("tests/runtime/compare_old.c"))
        .args(["-lm", "-lpthread", "-o"])
        .arg(&program)
        .output()
        .expect("run clang");
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&program).output().expect("run the comparison");
    assert_eq!(
        (
            String::from_utf8_lossy(&run.stdout).as_ref(),
            run.status.code()
        ),
        ("the same\n", Some(0)),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
}
