SHELL := /usr/bin/env bash

CARGO ?= cargo
AIC ?= cargo run --quiet --bin aic --
AIC_SELFHOST_BOOTSTRAP_TIMEOUT ?= 900
# Empty runs execution tests with the libtest default (one thread per CPU).
EXEC_TEST_THREADS ?=
# The programs of `make memory-fuzz-nightly`.
MEMORY_FUZZ_FIRST_SEED ?= 1
MEMORY_FUZZ_COUNT ?= 100000
# The programs of `make proofs-check-nightly`.
PROOF_FUZZ_COUNT ?= 2000
PROOF_FUZZ_FIRST_SEED ?= 1
# The pair of `make agent-pairs-check`. This one has the change of another person.
AGENT_PAIR ?= edit-by-another
# The requests of `make memory-soak-nightly`.
MEMORY_SOAK_REQUESTS ?= 1000000

# Puts a copy of the compiler at `$$aic`. With `make -j`, a `cargo` command of
# another job can replace `target/debug/aic` while a target starts it.
# A copy counts as an installed compiler, so it gets the path of our `std`.
COPY_AIC = export AIC_STD_ROOT="$(CURDIR)/std"; \
	aic="$$(python3 scripts/ci/example_programs.py target/tmp/$@/aic)"

# Names of the tests in `execution_tests` whose programs start threads.
THREAD_TESTS := exec_async exec_channel exec_closure_spawn exec_concurrency exec_fs_async \
	exec_fs_task exec_let_underscore exec_net exec_place_assignment_in_async \
	exec_prod_t1 exec_runtime exec_stale exec_tasks exec_tls

.DEFAULT_GOAL := help

# Every target of this file: none of them is a file.
.PHONY: $(shell sed -n 's/^\([a-z][a-z0-9-]*\):.*/\1/p' Makefile)

help:
	@echo "AICore developer commands"
	@echo "  make init          Install git hooks (pre-commit + pre-push)"
	@echo "  make ci            Full local CI (matches Linux CI job)"
	@echo "  make ci-fast       Fast local CI for quick iteration"
	@echo "  make check         Full validation except format/lint"
	@echo "  make fmt-check     Verify canonical formatting"
	@echo "  make lint          Run clippy"
	@echo "  make build         Build compiler"
	@echo "  make test-unit     Run unit tests"
	@echo "  make test-golden   Run parser/formatter golden tests"
	@echo "  make test-exec     Run LLVM execution tests"
	@echo "  make test-exec-levels Run them with programs at -O0 and at -O1 (EXEC_TEST_LEVELS)"
	@echo "  make test-std-and-cli Run the tests of std modules and of single commands"
	@echo "  make test-e7       Run E7 CLI + LSP integration tests"
	@echo "  make test-e8       Run E8 verification/fuzz/diff/matrix/perf tests"
	@echo "  make test-e8-rest-runtime-soak Run deterministic runtime parse/json/async soak gate"
	@echo "  make test-e8-concurrency-stress Run deterministic concurrency stress/replay gate"
	@echo "  make test-e8-nightly-fuzz Run long-running E8 fuzz stress tests"
	@echo "  make test-e9       Run E9 release/security operations tests"
	@echo "  make test-selfhost Run self-hosting parity harness tests"
	@echo "  make port-corpus   Write the corpus of the port again: all inputs of the tests (TEST=<file in tests/>, lib or none for a part)"
	@echo "  make port-corpus-check Check that the corpus has each source that the last tests compiled"
	@echo "  make port-build    Build the new compiler with the Rust compiler, to target/port/aicc"
	@echo "  make port-test     Run the unit tests of its packages"
	@echo "  make port-rules-check Check that its source is formatted, uses all that it has, and has no long function"
	@echo "  make port-names-check Check that no text in it names a part of this repository"
	@echo "  make port-equal    Check that each pair of the ratchet list is equal for the reference and the candidate"
	@echo "  make port-equal-all Compare them for the whole corpus (REFERENCE, CANDIDATE, OPTIONS)"
	@echo "  make port-gate     Measure both for the record of a gate (REFERENCE, CANDIDATE, OPTIONS)"
	@echo "  make port-status   Print the lines of Rust in each state of the port, and the share of equal pairs"
	@echo "  make port-ledger-check Check that each file in src/ has an entry in the ledger of the port"
	@echo "  make port-tables   Write the tables and the nodes of the Rust compiler as AICore source for the new compiler"
	@echo "  make port-tables-check Check that this source is what the Rust compiler has"
	@echo "  make selfhost-frozen-check Check the frozen self-host compiler packages with the Rust compiler"
	@echo "  make selfhost-parity Run reference/candidate compiler parity comparisons"
	@echo "  make selfhost-parity-candidate Build aic_selfhost and compare it against the Rust reference"
	@echo "  make selfhost-stage-matrix Test the self-host compiler of the last bootstrap with the cases of its manifest"
	@echo "  make selfhost-bootstrap Build the self-host demonstrator three times and compare the results"
	@echo "  make selfhost-bootstrap-report Generate bounded bootstrap readiness report without claiming readiness"
	@echo "  make selfhost-release-provenance Write down and check where the files of the self-host bootstrap come from"
	@echo "  make selfhost-default-build-check Check the evidence of the self-host bootstrap, and build the source of the self-host compiler with itself"
	@echo "  make selfhost-retirement-audit Verify Rust-reference retirement inventory remains blocked until approved"
	@echo "  make selfhost-retirement-reference-scan Scan active files for retired Rust reference path references"
	@echo "  make selfhost-retirement-bake-in-evidence Generate local #419 bake-in evidence from real release-preflight outputs"
	@echo "  make selfhost-retirement-rollback-evidence Validate #419 rollback restore from AIC_SELFHOST_ROLLBACK_REF"
	@echo "  make intrinsic-placeholder-guard Enforce AGX1 intrinsic declaration policy"
	@echo "  make test-command-style-guard Enforce canonical cargo test snippet style"
	@echo "  make verify-intrinsics Validate runtime intrinsic bindings"
	@echo "  make std-doc-check Verify std doc comments, and that no placeholder text is added"
	@echo "  make examples-check Validate example compile/check behavior"
	@echo "  make examples-run  Run executable example validations"
	@echo "  make examples-leak-check Run every example with leak and use-after-free detection"
	@echo "  make examples-asan-check Run every example with AddressSanitizer"
	@echo "  make examples-tsan-check Run every example that uses threads with ThreadSanitizer"
	@echo "  make memory-fuzz   Run random memory programs with a fixed seed"
	@echo "  make memory-fuzz-nightly Run MEMORY_FUZZ_COUNT (100000) random memory programs"
	@echo "  make memory-soak   Send 100,000 requests to a server and compare its memory"
	@echo "  make memory-soak-nightly The same with MEMORY_SOAK_REQUESTS (1000000) requests"
	@echo "  make memory-speed  Compare the speed of the memory programs with the baseline (macOS)"
	@echo "  make memory-counts  Compare the memory operations of some programs with the reviewed counts"
	@echo "  make memory-counts-update  Write the counts of this build, and print what changed"
	@echo "  make cached-builds  Compare 40 programs from the build cache with clean builds"
	@echo "  make cached-builds-all  The same with every example"
	@echo "  make ownership-check  Compare what some programs can do with memory with the reviewed reports"
	@echo "  make ownership-update  Write the reports of this build, and print what changed"
	@echo "  make proofs-check  Run the examples and some random programs with the checks that are proved"
	@echo "  make proofs-check-nightly The same with the execution tests and PROOF_FUZZ_COUNT (2000) programs"
	@echo "  make checks-gate   Compare the places that the compiler proves with the reviewed list"
	@echo "  make checks-update Write the list of this build, and print what changed"
	@echo "  make cost-summary  One table with the last results of the four gates about cost"
	@echo "  make program-speed Compare the speed of whole programs with the baseline and with Rust (nightly)"
	@echo "  make agent-tasks-check  Test the tasks for the test with AI agents, without an agent"
	@echo "  make agent-pairs-check  Test a pair of projects in AICore and Rust (AGENT_PAIR), without an agent"
	@echo "  make agent-pairs-check-nightly The same with all pairs and with recorded runs"
	@echo "  make packages-check  Build the packages of scripts/ci/packages.txt with this compiler (network)"
	@echo "  make last-release-check Check and build the examples of the last release with this compiler"
	@echo "  make packages-update The same, and write the list of their proved places"
	@echo "  make test-tsan     Run the thread tests with ThreadSanitizer (nightly)"
	@echo "  make integration-harness-offline Run offline external protocol harness gate"
	@echo "  make integration-harness-live Run live external protocol harness gate (opt-in)"
	@echo "  make no-null-lint  Ensure .aic sources do not use null semantics"
	@echo "  make cli-smoke     End-to-end CLI smoke test"
	@echo "  make docs-check    Validate docs, schema artifacts, every aic code block, links and the grammar"
	@echo "  make repro-check   Verify deterministic reproducibility manifest pipeline"
	@echo "  make security-audit Run release security audit checks"
	@echo "  make release-preflight Run all release readiness checks, including self-host bootstrap"

init: hooks-install
	@echo "hooks installed"

hooks-install:
	@mkdir -p .git/hooks
	@install -m 0755 scripts/hooks/pre-commit .git/hooks/pre-commit
	@install -m 0755 scripts/hooks/pre-push .git/hooks/pre-push
	@echo "installed .git/hooks/pre-commit"
	@echo "installed .git/hooks/pre-push"

hooks-uninstall:
	@rm -f .git/hooks/pre-commit .git/hooks/pre-push
	@echo "removed local git hooks"

# These two are last: without a debugger or `z3`, the last lines say what did not run.
ci: fmt-check lint check debugger-check solver-check port-corpus-check-after-tests

ci-fast: fmt-check build test-unit test-golden

check: build test-unit test-golden test-exec test-std-and-cli test-e7 test-e8 test-e9 test-selfhost selfhost-frozen-check selfhost-retirement-audit intrinsic-placeholder-guard test-command-style-guard verify-intrinsics std-doc-check examples-check examples-run examples-leak-check examples-asan-check examples-tsan-check memory-fuzz memory-soak memory-speed memory-counts cached-builds ownership-check checks-gate proofs-check agent-tasks-check agent-pairs-check port-ledger-check port-tables-check port-rules-check port-names-check port-build port-test port-equal integration-harness-offline no-null-lint cli-smoke docs-check security-audit repro-check

fmt-check:
	$(CARGO) fmt --all -- --check

lint:
	$(CARGO) clippy --all-features --lib
	$(CARGO) clippy --all-features --bins

build:
	$(CARGO) build --locked

test:
	$(CARGO) test --locked

test-unit:
	$(CARGO) test --locked --lib
	$(CARGO) test --locked --test unit_tests
	$(CARGO) test --locked --test ownership_tests
	$(CARGO) test --locked --test must_end_tests
	$(CARGO) test --locked --test unstable_std_tests
	$(CARGO) test --locked --test std_fields_tests
	$(CARGO) test --locked --test repo_hygiene_tests
	$(CARGO) test --locked --test diagnostic_catalog_tests

# The same tests for more than one level of `-O`: some faults show only at one of them.
EXEC_TEST_LEVELS ?= 0 1
test-exec-levels:
	for level in $(EXEC_TEST_LEVELS); do \
		echo "programs at -O$$level"; \
		AIC_EXEC_TEST_OPT_LEVEL=$$level $(CARGO) test --locked --test execution_tests$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",) || exit 1; \
	done

test-golden:
	$(CARGO) test --locked --test golden_tests
	$(CARGO) test --locked --test formatter_tests

test-exec:
	$(CARGO) test --locked --test execution_tests$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",)
	$(CARGO) test --locked --test memory_management_tests$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",)
	$(CARGO) test --locked --test element_access_tests$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",)
	$(CARGO) test --locked --test core_traits_tests$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",)
	$(CARGO) test --locked --test alias_value_tests$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",)
	$(CARGO) test --locked --test generic_map_tests$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",)
	$(CARGO) test --locked --test generic_instance_tests$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",)
	$(CARGO) test --locked --test handle_cleanup_tests$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",)
	$(CARGO) test --locked --test panic_cleanup_tests --test panic_catch_tests$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",)
	$(CARGO) test --locked --test out_of_memory_tests$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",)
	$(CARGO) test --locked --test reference_tests --test type_name_tests --test equal_names_tests --test debug_info_tests --test trace_lines_tests --test number_literal_tests --test number_text_tests --test unused_result_tests$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",)

# Every file in tests/ that no other target names, so a new file needs no line here.
STD_AND_CLI_TESTS = $(sort $(filter-out \
	$(shell grep -oE -- '--test [a-z0-9_]+' Makefile | cut -d ' ' -f 2), \
	$(patsubst tests/%.rs,%,$(wildcard tests/*.rs))))

test-std-and-cli:
	$(CARGO) test --locked $(addprefix --test ,$(STD_AND_CLI_TESTS))$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",)

test-e7:
	$(CARGO) test --locked --test e7_cli_tests
	$(CARGO) test --locked --test lsp_smoke_tests
	$(CARGO) test --locked --test agent_protocol_tests
	$(CARGO) test --locked --test agent_recipe_tests

test-e8:
	$(CARGO) test --locked --test e8_conformance_tests
	$(CARGO) test --locked --test check_build_parity_tests
	$(CARGO) test --locked --test e8_fuzz_tests
	$(CARGO) test --locked --test e8_differential_tests
	$(CARGO) test --locked --test e8_matrix_tests
	$(CARGO) test --locked --test e8_concurrency_stress_tests
	$(CARGO) test --locked --test e8_perf_tests
	python3 scripts/ci/rest-runtime-soak-gate.py

test-e8-rest-runtime-soak:
	python3 scripts/ci/rest-runtime-soak-gate.py

test-e8-concurrency-stress:
	$(CARGO) test --locked --test e8_concurrency_stress_tests

# The tests write down what they compile, for `port-corpus-check`.
CORPUS_TESTS = test-unit test-golden test-exec test-std-and-cli test-e7 test-e8 test-e9 test-selfhost solver-check debugger-check docs-check
$(CORPUS_TESTS): export AIC_RECORD_CORPUS ?= $(CURDIR)/target/port-corpus

port-corpus-check-after-tests: $(CORPUS_TESTS)
	$(MAKE) port-corpus-check

port-corpus-check:
	python3 scripts/port/corpus_tests.py
	python3 scripts/port/corpus.py check

# The candidate: the compiler in compiler/aicc/, built with the reference.
PORT_CANDIDATE := target/port/aicc

port-build:
	@mkdir -p $(dir $(PORT_CANDIDATE))
	$(COPY_AIC) && "$$aic" build compiler/aicc/tools/aicc --release -o $(PORT_CANDIDATE)

port-test:
	$(COPY_AIC) && "$$aic" test compiler/aicc

port-rules-check:
	$(COPY_AIC) && AIC="$$aic" python3 scripts/port/candidate_tests.py \
		&& python3 scripts/port/candidate.py rules --aic "$$aic"

port-names-check:
	python3 scripts/port/candidate.py names

# The comparison of the reference with the candidate, two commands of a compiler. OPTIONS are
# more options of the tool, such as `--time-limit 3 --memory-limit 3`. With `CANDIDATE=<command>`
# another compiler takes the place of the candidate.
port-equal port-equal-all: $(if $(CANDIDATE),,port-build)

# docs/selfhost/port-plan.md, "The Limits Of `make port-equal`", says why.
PORT_LIMITS := --time-limit 3 --memory-limit 3

port-equal:
	python3 scripts/port/equal_tests.py
	python3 scripts/port/gate_tests.py
	$(COPY_AIC) && python3 scripts/port/equal.py list --reference "$(or $(REFERENCE),$$aic)" \
		--candidate "$(or $(CANDIDATE),$(PORT_CANDIDATE))" $(PORT_LIMITS) $(OPTIONS)

# The numbers for the record of a gate, for example docs/selfhost/s1-result.md. Both compilers
# have to be release builds, and nothing else may run on the machine.
port-gate: $(if $(CANDIDATE),,port-build)
	@test -n "$(REFERENCE)" || { echo "port-gate: needs REFERENCE=<release build of aic>" >&2; exit 2; }
	$(COPY_AIC) && python3 scripts/port/gate.py --reference "$(REFERENCE)" \
		--candidate "$(or $(CANDIDATE),$(PORT_CANDIDATE))" $(OPTIONS)

port-equal-all:
	$(COPY_AIC) && python3 scripts/port/equal.py all --reference "$(or $(REFERENCE),$$aic)" \
		--candidate "$(or $(CANDIDATE),$(PORT_CANDIDATE))" $(OPTIONS)

# TEST=ownership_tests: only the tests of tests/ownership_tests.rs. TEST=lib: only those of src/.
# TEST=none: no test, for a new or removed .aic file.
port-corpus:
	CARGO="$(CARGO)" python3 scripts/port/corpus.py update$(if $(TEST), --test "$(TEST)",)

# The state of each file in src/: `python3 scripts/port/ledger.py set` changes an entry.
port-ledger-check:
	python3 scripts/port/ledger_tests.py
	python3 scripts/port/ledger.py check

port-status:
	@python3 scripts/port/ledger.py status

# The tables and the nodes that both compilers share, as AICore source in compiler/aicc/libs/.
port-tables:
	$(COPY_AIC) && python3 scripts/port/tables.py write --aic "$$aic"

port-tables-check:
	$(COPY_AIC) && AIC="$$aic" python3 scripts/port/tables_tests.py \
		&& python3 scripts/port/tables.py check --aic "$$aic"

solver-check:
	CARGO="$(CARGO)" ./scripts/ci/solver-check.sh

debugger-check:
	CARGO="$(CARGO)" ./scripts/ci/debugger-check.sh

test-e8-nightly-fuzz:
	$(CARGO) test --locked --test e8_fuzz_tests -- --ignored

test-tsan: export AIC_TSAN := 1
test-tsan: export TSAN_OPTIONS := halt_on_error=1:abort_on_error=0:exitcode=66
test-tsan:
	$(CARGO) test --locked --test execution_tests -- $(THREAD_TESTS)$(if $(EXEC_TEST_THREADS), --test-threads="$(EXEC_TEST_THREADS)",)
	$(CARGO) test --locked --test handle_cleanup_tests --test memory_management_tests --test generic_map_tests --test panic_cleanup_tests --test panic_catch_tests$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",)

test-e9:
	$(CARGO) test --locked --test e9_release_ops_tests --test release_files_tests

test-selfhost:
	$(CARGO) test --locked --test selfhost_parity_tests

selfhost-frozen-check:
	@set -e; $(COPY_AIC); \
	for pkg in compiler/aic/libs/*/ compiler/aic/tools/*/; do \
		if ! "$$aic" check "$$pkg" >/dev/null 2>&1; then \
			echo "selfhost-frozen-check: $$pkg no longer passes aic check (see docs/selfhost/scope-decision.md)"; \
			"$$aic" check "$$pkg"; \
			exit 1; \
		fi; \
	done; \
	echo "selfhost-frozen-check: ok"

selfhost-parity:
	@args=(--manifest "$${SELFHOST_PARITY_MANIFEST:-tests/selfhost/parity_manifest.json}" --reference "$${SELFHOST_REFERENCE:-cargo run --quiet --bin aic --}" --artifact-dir "$${SELFHOST_ARTIFACT_DIR:-target/selfhost-parity}" --report "$${SELFHOST_PARITY_REPORT:-target/selfhost-parity/report.json}"); \
	if [[ -n "$${SELFHOST_CANDIDATE:-}" ]]; then args+=(--candidate "$$SELFHOST_CANDIDATE"); fi; \
	python3 scripts/selfhost/parity.py "$${args[@]}"

selfhost-parity-candidate:
	$(AIC) build compiler/aic/tools/aic_selfhost -o target/aic_selfhost_candidate --compiler-mode reference
	SELFHOST_PARITY_MANIFEST=tests/selfhost/rust_vs_selfhost_manifest.json SELFHOST_CANDIDATE=target/aic_selfhost_candidate SELFHOST_ARTIFACT_DIR=target/selfhost-parity-candidate SELFHOST_PARITY_REPORT=target/selfhost-parity-candidate/report.json $(MAKE) selfhost-parity

selfhost-stage-matrix:
	@args=(--stage-compiler "$${SELFHOST_STAGE_COMPILER:-target/selfhost-bootstrap/stage2/aic_selfhost}" --manifest "$${SELFHOST_STAGE_MATRIX_MANIFEST:-tests/selfhost/stage_matrix_manifest.json}" --artifact-dir "$${SELFHOST_STAGE_MATRIX_ARTIFACT_DIR:-target/selfhost-stage-matrix}" --report "$${SELFHOST_STAGE_MATRIX_REPORT:-target/selfhost-stage-matrix/report.json}" --timeout "$${SELFHOST_STAGE_MATRIX_TIMEOUT:-90}"); \
	python3 scripts/selfhost/stage_matrix.py "$${args[@]}"

# `stage0` starts the compiler with `cargo run`. It has a time budget, which is not for the
# build of the Rust code, so that is done before.
selfhost-bootstrap: build
	python3 scripts/selfhost/bootstrap.py --mode supported --timeout "$(AIC_SELFHOST_BOOTSTRAP_TIMEOUT)"

selfhost-bootstrap-report: build
	python3 scripts/selfhost/bootstrap.py --mode experimental --allow-incomplete --timeout "$(AIC_SELFHOST_BOOTSTRAP_TIMEOUT)"

selfhost-release-provenance:
	python3 scripts/selfhost/release_provenance.py generate
	python3 scripts/selfhost/release_provenance.py verify

selfhost-default-build-check:
	@mkdir -p target/selfhost-default
	$(AIC) build compiler/aic/tools/aic_selfhost -o target/selfhost-default/aic_selfhost

selfhost-retirement-audit:
	python3 scripts/selfhost/retirement_audit.py --check --report target/selfhost-retirement/report.json

selfhost-retirement-reference-scan:
	python3 scripts/selfhost/retirement_reference_scan.py --report target/selfhost-retirement/reference-scan.json

selfhost-retirement-bake-in-evidence:
	@mkdir -p target/selfhost-retirement
	@set -euo pipefail; \
	host_os="$$(uname -s)"; \
	case "$$host_os" in Darwin) platform=macos ;; Linux) platform=linux ;; *) echo "unsupported host platform: $$host_os" >&2; exit 1 ;; esac; \
	commit="$$(git rev-parse HEAD)"; \
	recorded_at="$$(date -u +"%Y-%m-%dT%H:%M:%SZ")"; \
	entry="target/selfhost-retirement/bake-in-$$platform.json"; \
	candidate="target/selfhost-retirement/candidate-manifest-$$platform.json"; \
	report="target/selfhost-retirement/candidate-report-$$platform.json"; \
	python3 scripts/selfhost/retirement_evidence.py bake-in-entry \
		--platform "$$platform" \
		--source-commit "$$commit" \
		--recorded-at "$$recorded_at" \
		--bootstrap-report target/selfhost-bootstrap/report.json \
		--release-provenance target/selfhost-release/provenance.json \
		--default-build-artifact target/selfhost-default/aic_selfhost \
		--path-base "$$(pwd)" \
		--out "$$entry"; \
	python3 scripts/selfhost/retirement_evidence.py assemble-manifest \
		--manifest docs/selfhost/rust-reference-retirement.v1.json \
		--bake-in-entry "$$entry" \
		--out "$$candidate"; \
	python3 scripts/selfhost/retirement_audit.py \
		--manifest "$$candidate" \
		--evidence-root "$$(pwd)" \
		--check \
		--report "$$report"; \
	echo "wrote $$entry"; \
	echo "wrote $$candidate"; \
	echo "wrote $$report"

selfhost-retirement-rollback-evidence:
	@mkdir -p target/selfhost-retirement
	@set -euo pipefail; \
	source_ref="$${AIC_SELFHOST_ROLLBACK_REF:-}"; \
	if [ -z "$$source_ref" ]; then echo "set AIC_SELFHOST_ROLLBACK_REF=<last-rust-reference-tag-or-branch>" >&2; exit 1; fi; \
	git fetch --tags origin; \
	source_commit="$$(git rev-parse "$$source_ref^{commit}")"; \
	recorded_at="$$(date -u +"%Y-%m-%dT%H:%M:%SZ")"; \
	repo_root="$$(pwd)"; \
	worktree="$$repo_root/target/selfhost-retirement/rollback-worktree"; \
	cargo_log="$$repo_root/target/selfhost-retirement/rollback-cargo-build.log"; \
	audit_report="$$repo_root/target/selfhost-retirement/rollback-audit.json"; \
	audit_log="$$repo_root/target/selfhost-retirement/rollback-audit.log"; \
	marker_report="$$repo_root/target/selfhost-retirement/rollback-marker-scan.txt"; \
	entry="$$repo_root/target/selfhost-retirement/rollback-entry.json"; \
	candidate="$$repo_root/target/selfhost-retirement/candidate-manifest-rollback.json"; \
	report="$$repo_root/target/selfhost-retirement/candidate-report-rollback.json"; \
	cleanup() { git -C "$$repo_root" worktree remove --force "$$worktree" >/dev/null 2>&1 || true; }; \
	if git -C "$$repo_root" worktree list --porcelain | grep -Fqx "worktree $$worktree"; then cleanup; elif [ -e "$$worktree" ]; then rm -rf "$$worktree"; fi; \
	trap cleanup EXIT; \
	git -C "$$repo_root" worktree add --detach "$$worktree" HEAD >/dev/null; \
	( cd "$$worktree"; \
		git fetch --tags origin; \
		git checkout "$$source_ref" -- Cargo.toml Cargo.lock src tests; \
		cargo build --locked > "$$cargo_log" 2>&1; \
		python3 scripts/selfhost/retirement_audit.py --check --report "$$audit_report" > "$$audit_log" 2>&1; \
		changed_paths="$$(git diff --name-only -- Cargo.toml Cargo.lock src tests)"; \
		if [ -n "$$changed_paths" ]; then \
			AIC_MARKER_PATTERN="$$(printf '\\x54\\x4f\\x44\\x4f|\\x64\\x75\\x6d\\x6d\\x79|\\x73\\x74\\x75\\x62|\\x75\\x6e\\x69\\x6d\\x70\\x6c\\x65\\x6d\\x65\\x6e\\x74\\x65\\x64|\\x70\\x61\\x6e\\x69\\x63\\x5c\\x28\\x5c\\x22\\x74\\x6f\\x64\\x6f|\\x46\\x49\\x58\\x4d\\x45')"; \
			set +e; \
			printf '%s\n' "$$changed_paths" | xargs rg -n "$$AIC_MARKER_PATTERN" > "$$marker_report"; \
			scan_rc=$$?; \
			set -e; \
			if [ "$$scan_rc" -gt 1 ]; then exit "$$scan_rc"; fi; \
		else \
			: > "$$marker_report"; \
		fi; \
		if [ -s "$$marker_report" ]; then cat "$$marker_report" >&2; exit 1; fi; \
	); \
	python3 scripts/selfhost/retirement_evidence.py rollback-entry \
		--source-ref "$$source_ref" \
		--source-commit "$$source_commit" \
		--recorded-at "$$recorded_at" \
		--cargo-build-log "$$cargo_log" \
		--retirement-audit-report "$$audit_report" \
		--marker-scan-report "$$marker_report" \
		--out "$$entry"; \
	python3 scripts/selfhost/retirement_evidence.py assemble-manifest \
		--manifest docs/selfhost/rust-reference-retirement.v1.json \
		--rollback-entry "$$entry" \
		--out "$$candidate"; \
	python3 scripts/selfhost/retirement_audit.py \
		--manifest "$$candidate" \
		--evidence-root "$$repo_root" \
		--check \
		--report "$$report"; \
	echo "source_ref=$$source_ref"; \
	echo "source_commit=$$source_commit"; \
	echo "wrote $$entry"; \
	echo "wrote $$candidate"; \
	echo "wrote $$report"

intrinsic-placeholder-guard:
	python3 scripts/ci/intrinsic_placeholder_guard.py

test-command-style-guard:
	python3 scripts/ci/test_command_style_guard.py

verify-intrinsics:
	@set -e; \
	tmp_dir="$$(mktemp -d "$${TMPDIR:-/tmp}/aic-verify-intrinsics.XXXXXX")"; \
	trap 'rm -rf "$$tmp_dir"' EXIT; \
	$(COPY_AIC); \
	"$$aic" verify-intrinsics std --json >"$$tmp_dir/report.json"; \
	python3 -m json.tool "$$tmp_dir/report.json" >/dev/null

std-doc-check:
	python3 scripts/ci/std_doc_coverage.py --check

examples-check:
	./scripts/ci/examples.sh check

examples-run:
	./scripts/ci/examples.sh run

examples-leak-check:
	python3 scripts/ci/leak-gate.py

examples-asan-check:
	python3 scripts/ci/sanitizer-gate.py address

examples-tsan-check:
	python3 scripts/ci/sanitizer-gate.py thread

memory-fuzz:
	python3 scripts/ci/memory_fuzz_tests.py
	python3 scripts/ci/memory-fuzz.py
	python3 scripts/ci/memory-fuzz.py --panics calls --count 50
	python3 scripts/ci/memory-fuzz.py --panics drops --count 50

# The front end takes most of the time, so this uses a release build.
memory-fuzz-nightly:
	$(CARGO) build --locked --release --bin aic
	python3 scripts/ci/memory-fuzz.py --aic target/release/aic --batch 100 --normal-every 5 --parts-every 5 \
		--first-seed "$(MEMORY_FUZZ_FIRST_SEED)" --count "$(MEMORY_FUZZ_COUNT)" \
		--output target/e8/memory-fuzz
	python3 scripts/ci/memory-fuzz.py --aic target/release/aic --batch 100 --normal-every 5 --parts-every 5 --panics calls \
		--first-seed "$(MEMORY_FUZZ_FIRST_SEED)" --count "$$(( $(MEMORY_FUZZ_COUNT) / 10 ))" \
		--output target/e8/memory-fuzz
	python3 scripts/ci/memory-fuzz.py --aic target/release/aic --batch 100 --normal-every 5 --parts-every 5 --panics drops \
		--first-seed "$(MEMORY_FUZZ_FIRST_SEED)" --count "$$(( $(MEMORY_FUZZ_COUNT) / 10 ))" \
		--output target/e8/memory-fuzz

packages-check:
	python3 scripts/ci/packages.py
	python3 scripts/release/last_release.py packages

last-release-check:
	python3 scripts/release/last_release.py examples

# Writes the proved places of the packages to benchmarks/checks/packages.json, for a review.
packages-update:
	python3 scripts/ci/packages.py --update

memory-soak:
	python3 scripts/ci/memory_soak_tests.py
	python3 scripts/ci/memory-soak.py

memory-soak-nightly:
	python3 scripts/ci/memory-soak.py --requests "$(MEMORY_SOAK_REQUESTS)"

memory-speed:
	python3 scripts/ci/memory_speed_tests.py
	python3 scripts/ci/program_speed_tests.py
	python3 scripts/ci/nightly_local_tests.py
	python3 scripts/ci/rust_comparison_tests.py
	python3 scripts/ci/memory-speed.py

# AGAINST=REF also compares with the commit where this branch left REF.
memory-counts:
	python3 scripts/ci/memory_counts_tests.py
	python3 scripts/ci/memory-counts.py $(if $(AGAINST),--against "$(AGAINST)")

# Writes the counts of this build to benchmarks/memory/counts.json, for a review.
memory-counts-update:
	python3 scripts/ci/memory-counts.py --update

cached-builds:
	python3 scripts/ci/compiler_work_tests.py
	python3 scripts/ci/cached_builds_tests.py
	python3 scripts/ci/cached-builds.py
	python3 scripts/ci/cached-builds.py --option=--release

cached-builds-all:
	python3 scripts/ci/cached-builds.py --all
	python3 scripts/ci/cached-builds.py --all --option=--release

# AGAINST=REF also compares with the commit where this branch left REF, and its std.
ownership-check:
	python3 scripts/ci/ownership_gate_tests.py
	python3 scripts/ci/cost_summary_tests.py
	python3 scripts/ci/ownership-gate.py $(if $(AGAINST),--against "$(AGAINST)")

# Writes the reports of this build to benchmarks/memory/ownership/, for a review.
ownership-update:
	python3 scripts/ci/ownership-gate.py --update

# With AIC_CHECK_PROOFS=1, a program keeps the checks that the compiler proves, and says that
# the proof is wrong when one of them fails.
proofs-check:
	python3 scripts/ci/proofs-gate.py
	python3 scripts/ci/proof-fuzz.py

proofs-check-nightly:
	$(CARGO) build --locked --release --bin aic
	python3 scripts/ci/proofs-gate.py --aic target/release/aic --compare
	python3 scripts/ci/proof-fuzz.py --aic target/release/aic --compare \
		--output target/e8/proof-fuzz \
		--first-seed "$(PROOF_FUZZ_FIRST_SEED)" --count "$(PROOF_FUZZ_COUNT)"
	AIC_CHECK_PROOFS=1 $(MAKE) test-exec

checks-gate:
	python3 scripts/ci/checks_gate_tests.py
	python3 scripts/ci/checks-gate.py

# Writes the list of this build to benchmarks/checks/examples.json, for a review.
checks-update:
	python3 scripts/ci/checks-gate.py --update

# Reads the reports in target/e8/ and measures nothing.
cost-summary:
	python3 scripts/ci/cost-summary.py

program-speed:
	python3 scripts/ci/program-speed.py

agent-tasks-check:
	python3 scripts/ci/agent-tasks.py self-test
	python3 scripts/ci/test_agent_tasks.py

# Builds one pair. The other tests of the scripts build many projects, so they run each night.
agent-pairs-check:
	python3 scripts/ci/agent-pairs.py self-test --pair $(AGENT_PAIR)
	python3 scripts/ci/test_agent_pairs.py Parts

agent-pairs-check-nightly:
	python3 scripts/ci/agent-pairs.py self-test
	python3 scripts/ci/test_agent_pairs.py

integration-harness-offline:
	python3 scripts/ci/integration-harness.py --mode offline

integration-harness-live:
	python3 scripts/ci/integration-harness.py --mode live

cli-smoke:
	./scripts/ci/cli-smoke.sh

repro-check:
	python3 scripts/release/release_ops.py manifest --output target/release/repro-manifest.json
	python3 scripts/release/release_ops.py verify-manifest --manifest target/release/repro-manifest.json

security-audit:
	python3 scripts/release/release_ops.py security-audit

release-preflight: ci selfhost-bootstrap selfhost-release-provenance selfhost-default-build-check repro-check security-audit

docs-check:
	$(CARGO) test --locked --test doc_code_blocks_tests
	$(CARGO) test --locked --test grammar_conformance_tests
	$(CARGO) test --locked --test doc_links_tests
	@test -f docs/spec.md
	@test -f docs/ir-schema.md
	@test -f docs/id-allocation.md
	@test -f docs/agent-recipes/capabilities.md
	@test -f docs/diagnostic-codes.md
	@test -f docs/cli-contract.md
	@test -f docs/sarif.md
	@test -f docs/ide-integration.md
	@test -f docs/llvm-backend.md
	@test -f docs/selfhost/backend-llvm.md
	@test -f docs/selfhost/driver.md
	@test -f docs/agent-tooling/README.md
	@test -f docs/agent-tooling/protocol-v1.md
	@test -f docs/agent-tooling/incremental-daemon.md
	@test -f docs/agent-recipes/README.md
	@test -f docs/agent-recipes/feature-loop.md
	@test -f docs/agent-recipes/bugfix-loop.md
	@test -f docs/agent-recipes/refactor-loop.md
	@test -f docs/agent-recipes/diagnostics-loop.md
	@test -f docs/agent-tooling/schemas/parse-response.schema.json
	@test -f docs/agent-tooling/schemas/check-response.schema.json
	@test -f docs/agent-tooling/schemas/build-response.schema.json
	@test -f docs/agent-tooling/schemas/fix-response.schema.json
	@test -f docs/agent-tooling/schemas/testgen-response.schema.json
	@test -f docs/package-workflow.md
	@test -f docs/agent-recipes/rest-services.md
	@test -f docs/package-ecosystem/README.md
	@test -f docs/package-ecosystem/publish-consume.md
	@test -f docs/package-ecosystem/workspaces-and-locks.md
	@test -f docs/package-ecosystem/ffi-and-supply-chain.md
	@test -f docs/package-ecosystem/failure-playbooks.md
	@test -f docs/io-filesystem.md
	@test -f docs/io-process-env-path.md
	@test -f docs/io-concurrency-runtime.md
	@test -f docs/io-api-reference.md
	@test -f docs/io-cookbook.md
	@test -f docs/agent-recipes/io.md
	@test -f docs/io-migration.md
	@test -f docs/intrinsics-runtime-bindings.md
	@test -f docs/io-runtime/README.md
	@test -f docs/io-runtime/net-time-rand.md
	@test -f docs/async-event-loop.md
	@test -f docs/io-runtime/error-model.md
	@test -f docs/io-runtime/integration-harness.md
	@test -f docs/io-runtime/lifecycle-playbook.md
	@test -f docs/data-regex.md
	@test -f docs/std-compatibility.md
	@test -f docs/maintainer/e8-verification-gates.md
	@test -f docs/verification-quality/README.md
	@test -f docs/verification-quality/contracts-proof-obligations.md
	@test -f docs/verification-quality/effect-protocols.md
	@test -f docs/verification-quality/fuzz-differential-runbook.md
	@test -f docs/verification-quality/concurrency-stress-replay.md
	@test -f docs/verification-quality/perf-sla-playbook.md
	@test -f docs/verification-quality/incident-reproduction.md
	@test -f docs/maintainer/release-security-ops.md
	@test -f docs/security-ops/README.md
	@test -f docs/security-ops/release-runbook.md
	@test -f docs/security-ops/sandbox-operations.md
	@test -f docs/security-ops/telemetry.md
	@test -f docs/security-ops/telemetry.schema.json
	@test -f docs/security-ops/tls-policy.v1.json
	@test -f docs/release/lts-policy.md
	@test -f docs/release/verify-download.md
	@test -f docs/release/compatibility-matrix.json
	@test -f docs/security-ops/migration.md
	@test -f docs/security-ops/incident-response.md
	@test -f docs/security-threat-model.md
	@test -f docs/selfhost/README.md
	@test -f docs/selfhost/stage-matrix.md
	@test -f docs/selfhost/performance.md
	@test -f docs/selfhost/release-provenance.md
	@test -f docs/selfhost/supported-operation-runbook.md
	@test -f docs/selfhost/bootstrap-budgets.v1.json
	@test -f docs/selfhost/rust-reference-retirement.md
	@test -f docs/selfhost/rust-reference-retirement.v1.json
	@test -f scripts/selfhost/retirement_evidence.py
	@test -f scripts/selfhost/retirement_reference_scan.py
	@test -f docs/compatibility-migration-policy.md
	@python3 scripts/release/release_files.py open >/dev/null
	@test -f docs/std-api-baseline.json
	@python3 -m json.tool tests/selfhost/parity_manifest.json >/dev/null
	@python3 -m json.tool tests/selfhost/stage_matrix_manifest.json >/dev/null
	@python3 -m json.tool docs/selfhost/bootstrap-budgets.v1.json >/dev/null
	@python3 -m json.tool docs/selfhost/rust-reference-retirement.v1.json >/dev/null
	@python3 -m json.tool docs/diagnostics.schema.json >/dev/null
	@python3 -m json.tool docs/agent-tooling/schemas/parse-response.schema.json >/dev/null
	@python3 -m json.tool docs/agent-tooling/schemas/check-response.schema.json >/dev/null
	@python3 -m json.tool docs/agent-tooling/schemas/build-response.schema.json >/dev/null
	@python3 -m json.tool docs/agent-tooling/schemas/fix-response.schema.json >/dev/null
	@python3 -m json.tool docs/agent-tooling/schemas/testgen-response.schema.json >/dev/null
	@python3 -m json.tool docs/release/compatibility-matrix.json >/dev/null
	@python3 -m json.tool docs/security-ops/tls-policy.v1.json >/dev/null
	@grep -Fq "supported-operation-runbook.md" docs/index.md
	@grep -Fq "supported-operation-runbook.md" docs/selfhost/README.md
	@grep -Fq "## Operating Modes" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "## Host Setup" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "## Failure Triage" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "## Fallback And Rollback" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "## Issue Closure Policy" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "## Evidence Comment Template" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "AIC_MARKER_PATTERN" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "_dyld_start" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "core compiler" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "AIC_COMPILER_MODE=fallback" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "Rust Reference Retirement Audit" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "target/selfhost-retirement/report.json" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "python3 scripts/selfhost/retirement_audit.py --require-approved" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "bootstrap_report_sha256" docs/selfhost/rust-reference-retirement.md
	@grep -Fq "Rollback Validation Evidence" docs/selfhost/rust-reference-retirement.md
	@grep -Fq "Class Decision Evidence" docs/selfhost/rust-reference-retirement.md
	@grep -Fq "rollback.validation_evidence" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "retirement_decision" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "scripts/selfhost/retirement_evidence.py" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "scripts/selfhost/retirement_reference_scan.py" docs/selfhost/supported-operation-runbook.md
	@grep -Fq -- "--path-base" docs/selfhost/supported-operation-runbook.md
	@grep -Fq -- "--evidence-root" docs/selfhost/supported-operation-runbook.md
	@grep -Fq "aicore-rust-reference-retirement-reference-scan-v1" docs/selfhost/rust-reference-retirement.md
	@grep -Fq "requires_production_budget_defaults" docs/selfhost/rust-reference-retirement.v1.json
	@grep -Fq "selfhost-default-build-check" Makefile
	@grep -Fq "selfhost-retirement-audit" Makefile
	@grep -Fq "selfhost-retirement-reference-scan" Makefile
	@grep -Fq "selfhost-retirement-bake-in-evidence" Makefile
	@grep -Fq "selfhost-retirement-rollback-evidence" Makefile
	@grep -Fq "fn tcp_send(stream: TcpStream, payload: Bytes) -> Result[Int, NetError] effects { net }" docs/io-api-reference.md
	@grep -Fq "fn tcp_recv(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net }" docs/io-api-reference.md
	@grep -Fq "fn udp_send_to(socket: UdpSocket, addr: String, payload: Bytes) -> Result[Int, NetError] effects { net }" docs/io-api-reference.md
	@grep -Fq "fn tcp_send(stream: TcpStream, payload: Bytes) -> Result[Int, NetError] effects { net }" docs/io-runtime/net-time-rand.md
	@grep -Fq "fn tcp_recv(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net }" docs/io-runtime/net-time-rand.md
	@grep -Fq "fn udp_send_to(socket: UdpSocket, addr: String, payload: Bytes) -> Result[Int, NetError] effects { net }" docs/io-runtime/net-time-rand.md
	@grep -Fq "async_wait_string(op, timeout_ms) -> Result[Bytes, NetError]" docs/async-event-loop.md
	@grep -Fq "Timeout => Bytes { data: \"\" }" docs/io-runtime/lifecycle-playbook.md
	@if [ "$${AIC_REQUIRE_PROTOCOL_EXAMPLES:-0}" = "1" ]; then \
		test -f docs/agent-recipes/secure-postgres-tls-scram-loop.md; \
		test -f docs/security-ops/postgres-tls-scram-replay.v1.json; \
		python3 -m json.tool docs/security-ops/postgres-tls-scram-replay.v1.json >/dev/null; \
	fi
	@grep -q "aic init" README.md
	@grep -q "aic check" README.md
	@grep -q "aic fmt" README.md
	@grep -q "aic ir" README.md
	@grep -q "aic ir-migrate" README.md
	@grep -q "aic migrate" README.md
	@grep -q "aic build" README.md
	@grep -q "aic lock" README.md
	@grep -q "aic doc" README.md
	@grep -q "aic explain" README.md
	@grep -q "aic lsp" README.md
	@grep -q "aic daemon" README.md
	@grep -q "aic test" README.md
	@grep -q "aic run" README.md
	@grep -q "aic contract" README.md
	@grep -q "docs/agent-recipes/rest-services.md" README.md
	@$(CARGO) test --locked --test agent_recipe_tests tutorial_chapters_and_agent_steps_contract_is_deterministic -- --exact
	@$(CARGO) test --locked --test agent_recipe_tests std_api_docs_explain_human_and_machine_readable_outputs -- --exact
	@$(CARGO) test --locked --test agent_recipe_tests std_api_docs_test_commands_generate_expected_files_for_module_and_std_inputs -- --exact
	@set -e; $(COPY_AIC); \
	"$$aic" std-compat --check --baseline docs/std-api-baseline.json >/dev/null
	python3 scripts/release/release_ops.py policy
	python3 scripts/release/last_release_tests.py
	python3 scripts/release/last_release.py removals

# The language has no `null`. A comment may name it, for example the one of JSON.
no-null-lint:
	@if matches="$$(rg -n --glob '*.aic' --glob '!examples/ops/migration_v1_to_v2/**' '\bnull\b' examples std tests/golden | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//')"; then \
		echo "forbidden 'null' token found in AIC source files:" >&2; \
		printf '%s\n' "$$matches" >&2; \
		exit 1; \
	fi
