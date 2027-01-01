//! The functions of the library that compile a source, with the names of the library.
//!
//! When the tests record what they compile (`LIYANA_RECORD_CORPUS`), these write the source
//! down first. So a test uses `support::library::driver::run_frontend` and not
//! `liyana::driver::run_frontend`, and `tests/repo_hygiene_tests.rs` finds a test that
//! does not.

use std::path::Path;

use super::corpus::{self, Caller};

fn caller() -> Option<Caller> {
    corpus::caller(super::FILE)
}

fn path(call: &str, input: &Path) {
    if let Some(caller) = caller() {
        caller.path(call, input);
    }
}

fn text(call: &str, file: &str, source: &str) {
    if let Some(caller) = caller() {
        caller.text(call, file, source);
    }
}

pub mod attr_test_runner {
    use super::Path;
    use liyana::attr_test_runner as library;
    use liyana::test_harness::HarnessReport;

    pub fn run_attribute_tests(
        root: &Path,
        filter: Option<&str>,
        seed: u64,
    ) -> anyhow::Result<HarnessReport> {
        super::path("attr_test_runner::run_attribute_tests", root);
        library::run_attribute_tests(root, filter, seed)
    }
}

pub mod conformance {
    use super::Path;
    use liyana::conformance::{self as library, ConformanceCatalog, ConformanceReport};

    pub fn run_catalog(
        root: &Path,
        catalog: &ConformanceCatalog,
    ) -> anyhow::Result<ConformanceReport> {
        super::path("conformance::run_catalog", root);
        library::run_catalog(root, catalog)
    }
}

pub mod differential {
    use super::Path;
    use liyana::differential::{self as library, DifferentialCaseResult, DifferentialReport};

    pub fn run_roundtrip_corpus(path: &Path) -> anyhow::Result<DifferentialReport> {
        super::path("differential::run_roundtrip_corpus", path);
        library::run_roundtrip_corpus(path)
    }

    pub fn run_roundtrip_file(path: &Path) -> anyhow::Result<DifferentialCaseResult> {
        super::path("differential::run_roundtrip_file", path);
        library::run_roundtrip_file(path)
    }
}

pub mod driver {
    use std::path::PathBuf;

    use super::Path;
    use liyana::driver::{self as library, FrontendOptions, FrontendOutput};
    use liyana::package_loader::Sources;

    use super::corpus;

    /// Keeps the name of the test for the new thread.
    pub fn run_on_compiler_stack<F, R>(name: &str, work: F) -> std::io::Result<R>
    where
        F: FnOnce() -> R + Send,
        R: Send,
    {
        library::run_on_compiler_stack(name, corpus::in_new_thread(work))
    }

    pub fn run_frontend(path: &Path) -> anyhow::Result<FrontendOutput> {
        super::path("driver::run_frontend", path);
        library::run_frontend(path)
    }

    pub fn run_frontend_for_diagnostics(
        path: &Path,
        options: FrontendOptions,
    ) -> anyhow::Result<FrontendOutput> {
        super::path("driver::run_frontend_for_diagnostics", path);
        library::run_frontend_for_diagnostics(path, options)
    }

    pub fn run_frontend_with_options(
        path: &Path,
        options: FrontendOptions,
    ) -> anyhow::Result<FrontendOutput> {
        super::path("driver::run_frontend_with_options", path);
        library::run_frontend_with_options(path, options)
    }

    pub fn run_frontend_with_sources(
        path: &Path,
        options: FrontendOptions,
        sources: &Sources,
    ) -> anyhow::Result<FrontendOutput> {
        if let Some(caller) = super::caller() {
            caller.open("driver::run_frontend_with_sources", path, sources);
        }
        library::run_frontend_with_sources(path, options, sources)
    }

    pub fn run_frontend_without_tests(
        path: &Path,
        options: FrontendOptions,
    ) -> anyhow::Result<FrontendOutput> {
        super::path("driver::run_frontend_without_tests", path);
        library::run_frontend_without_tests(path, options)
    }

    pub fn build(path: &Path, output: &Path) -> anyhow::Result<PathBuf> {
        super::path("driver::build", path);
        library::build(path, output)
    }
}

pub mod execution_matrix {
    use super::Path;
    use liyana::execution_matrix::{self as library, ExecutionMatrixDefinition, MatrixReport};

    pub fn run_host_matrix(
        root: &Path,
        matrix: &ExecutionMatrixDefinition,
    ) -> anyhow::Result<MatrixReport> {
        super::path("execution_matrix::run_host_matrix", root);
        library::run_host_matrix(root, matrix)
    }
}

pub mod formatter {
    use liyana::formatter::{self as library, FormatError};

    pub fn format_source(source: &str, file: &str) -> Result<String, FormatError> {
        super::text("formatter::format_source", file, source);
        library::format_source(source, file)
    }
}

pub mod lexer {
    use liyana::diagnostics::Diagnostic;
    use liyana::lexer::{self as library, Comment, Token};

    pub fn lex(source: &str, file: &str) -> (Vec<Token>, Vec<Diagnostic>) {
        super::text("lexer::lex", file, source);
        library::lex(source, file)
    }

    pub fn lex_with_comments(
        source: &str,
        file: &str,
    ) -> (Vec<Token>, Vec<Comment>, Vec<Diagnostic>) {
        super::text("lexer::lex_with_comments", file, source);
        library::lex_with_comments(source, file)
    }
}

pub mod metrics {
    use super::Path;
    use liyana::metrics::{self as library, MetricsReport};

    pub fn build_report(input: &Path) -> anyhow::Result<MetricsReport> {
        super::path("metrics::build_report", input);
        library::build_report(input)
    }
}

pub mod package_loader {
    use super::Path;
    use liyana::package_loader::{self as library, PackageLoadResult};

    pub fn load_entry(input: &Path) -> anyhow::Result<PackageLoadResult> {
        super::path("package_loader::load_entry", input);
        library::load_entry(input)
    }
}

pub mod parser {
    use liyana::ast::Program;
    use liyana::diagnostics::Diagnostic;
    use liyana::parser as library;

    pub fn parse(source: &str, file: &str) -> (Option<Program>, Vec<Diagnostic>) {
        super::text("parser::parse", file, source);
        library::parse(source, file)
    }
}

pub mod property_test_runner {
    use super::Path;
    use liyana::property_test_runner as library;
    use liyana::test_harness::HarnessReport;

    pub fn run_property_tests(
        root: &Path,
        filter: Option<&str>,
        seed: u64,
    ) -> anyhow::Result<HarnessReport> {
        super::path("property_test_runner::run_property_tests", root);
        library::run_property_tests(root, filter, seed)
    }
}

pub mod semantic_diff {
    use super::Path;
    use liyana::semantic_diff::{self as library, SemanticDiffReport};

    pub fn diff_files(old_file: &Path, new_file: &Path) -> anyhow::Result<SemanticDiffReport> {
        super::path("semantic_diff::diff_files", old_file);
        super::path("semantic_diff::diff_files", new_file);
        library::diff_files(old_file, new_file)
    }
}

pub mod symbol_query {
    use super::Path;
    use liyana::symbol_query::{
        self as library, QueryError, QueryFilters, QueryReport, SymbolRecord,
    };

    pub fn list_symbols(entry_path: &Path) -> anyhow::Result<Vec<SymbolRecord>> {
        super::path("symbol_query::list_symbols", entry_path);
        library::list_symbols(entry_path)
    }

    pub fn query_symbols(
        entry_path: &Path,
        filters: QueryFilters,
    ) -> Result<QueryReport, QueryError> {
        super::path("symbol_query::query_symbols", entry_path);
        library::query_symbols(entry_path, filters)
    }
}

pub mod test_harness {
    use super::Path;
    use liyana::test_harness::{self as library, GoldenMode, HarnessMode, HarnessReport};
    use liyana::test_program::RunSettings;

    pub fn run_harness(root: &Path, mode: HarnessMode) -> anyhow::Result<HarnessReport> {
        super::path("test_harness::run_harness", root);
        library::run_harness(root, mode)
    }

    pub fn run_harness_with_settings(
        root: &Path,
        mode: HarnessMode,
        golden_mode: GoldenMode,
        settings: &RunSettings,
    ) -> anyhow::Result<HarnessReport> {
        super::path("test_harness::run_harness_with_settings", root);
        library::run_harness_with_settings(root, mode, golden_mode, settings)
    }
}

pub mod testgen {
    use super::Path;
    use liyana::testgen::{self as library, TestStrategy, TestgenResponse};

    pub fn generate(
        project_root: &Path,
        strategy: TestStrategy,
        target_tokens: &[String],
        seed: u64,
        emit_dir: Option<&Path>,
        use_solver: bool,
    ) -> anyhow::Result<TestgenResponse> {
        super::path("testgen::generate", project_root);
        library::generate(
            project_root,
            strategy,
            target_tokens,
            seed,
            emit_dir,
            use_solver,
        )
    }
}
