//! What the gates check for an example. Use it with
//! `#[path = "support/example_checks.rs"] mod example_checks;`.

/// The checks of `make examples-check` and `make examples-run` for an example, such as
/// `prints 42`. A file that fails `liyana check` on purpose has its codes here.
pub fn checks_of_example(path: &str) -> Vec<String> {
    let mut checks = Vec::new();
    for list in ["example-results.txt", "example-check-failures.txt"] {
        let list = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("scripts/ci")
            .join(list);
        let text = std::fs::read_to_string(&list)
            .unwrap_or_else(|err| panic!("read {}: {err}", list.display()));
        checks.extend(
            text.lines()
                .filter_map(|line| line.split_once(' '))
                .filter(|(name, _)| *name == path)
                .map(|(_, check)| check.to_string()),
        );
    }
    checks
}
