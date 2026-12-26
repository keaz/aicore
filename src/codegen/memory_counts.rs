//! Builds that count memory operations: `aic run --count-memory` and
//! `aic build --count-memory`.
//!
//! The runtime counts, because generated code calls it for each operation in such a
//! build (see `generator_memory::count_in_runtime`). [`count_memory`] adds what only the
//! compiler knows: the facts about the build for the report, and the one operation that
//! no function of the runtime sees.

use sha2::{Digest, Sha256};

use super::escape_llvm_string;

/// The first line of a function that gives a write into a box a cell of its own, and the
/// label of the way with another owner. See `Generator::own_cell_fn`.
const OWN_CELL: &str = " @aic_mem_box_own_";
const SHARED_CELL: &str = "shared:";

/// Adds the facts about the build to the generated code. `build` is a JSON object that the
/// report shows as it is. The report goes to `output` when the environment of the program
/// does not name a file; without both there is none.
pub fn count_memory(llvm_ir: &str, build: &serde_json::Value, output: Option<&str>) -> String {
    let mut result = String::with_capacity(llvm_ir.len() + 1024);
    let mut is_own_cell = false;
    for line in llvm_ir.split_inclusive('\n') {
        if line.starts_with("define ") {
            is_own_cell = line.contains(OWN_CELL);
        }
        result.push_str(line);
        if is_own_cell && line.trim_end() == SHARED_CELL {
            result.push_str("  call void @aic_rt_count_detach()\n");
        }
    }
    result.push_str("\ndeclare void @aic_rt_count_detach()\n");
    push_text(&mut result, "aic_count_build", &build.to_string());
    push_text(&mut result, "aic_count_output", output.unwrap_or_default());
    result
}

fn push_text(llvm_ir: &mut String, name: &str, text: &str) {
    llvm_ir.push_str(&format!(
        "@{name} = constant [{} x i8] c\"{}\\00\"\n",
        text.len() + 1,
        escape_llvm_string(text)
    ));
}

/// Identifies the code that runs: what the compiler wrote and the runtime.
pub fn code_fingerprint(llvm_ir: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(llvm_ir);
    hasher.update(super::runtime_c_source());
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_into_a_shared_box_counts() {
        let llvm_ir = "\
define internal i64* @aic_mem_box_own_3(i64* %slot) {
shared:
  ret i64* null
}
define i64 @f() {
shared:
  ret i64 1
}
";
        let counted = count_memory(llvm_ir, &serde_json::json!({"input": "a\"b"}), None);
        assert_eq!(
            counted.matches("call void @aic_rt_count_detach()").count(),
            1
        );
        let (own_cell, other) = counted
            .split_once("define i64 @f()")
            .expect("both functions");
        assert!(own_cell.contains("shared:\n  call void @aic_rt_count_detach()\n  ret i64* null"));
        assert!(other.contains("shared:\n  ret i64 1"));
        assert!(other.contains(
            r#"@aic_count_build = constant [17 x i8] c"{\22input\22:\22a\5C\22b\22}\00""#
        ));
        assert!(other.contains(r#"@aic_count_output = constant [1 x i8] c"\00""#));
    }
}
