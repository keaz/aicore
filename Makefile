SHELL := /usr/bin/env bash

CARGO ?= cargo
LIYANA ?= cargo run --quiet --bin liyana --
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

# Puts a copy of the compiler at `$$liyana`. With `make -j`, a `cargo` command of
# another job can replace `target/debug/liyana` while a target starts it.
# A copy counts as an installed compiler, so it gets the path of our `std`.
COPY_LIYANA = export LIYANA_STD_ROOT="$(CURDIR)/std"; \
	liyana="$$(python3 scripts/ci/example_programs.py target/tmp/$@/liyana)"

# Names of the tests in `execution_tests` whose programs start threads.
THREAD_TESTS := exec_async exec_channel exec_closure_spawn exec_concurrency exec_fs_async \
	exec_fs_task exec_let_underscore exec_net exec_place_assignment_in_async \
	exec_prod_t1 exec_runtime exec_stale exec_tasks exec_tls

.DEFAULT_GOAL := help

# Every target of this file: none of them is a file.
.PHONY: $(shell sed -n 's/^\([a-z][a-z0-9-]*\):.*/\1/p' Makefile)

help:
	@echo "Liyana developer commands"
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
	@echo "  make port-corpus   Write the corpus of the port again: all inputs of the tests (TEST=<file in tests/>, lib or none for a part)"
	@echo "  make port-corpus-check Check that the corpus has each source that the last tests compiled"
	@echo "  make port-build    Build the new compiler with the Rust compiler, to target/port/liyanac"
	@echo "  make port-test     Run the unit tests of its packages"
	@echo "  make port-rules-check Check that its source is formatted, uses all that it has, and has no long function"
	@echo "  make port-names-check Check that no text in it names a part of this repository"
	@echo "  make port-equal    Check that each pair of the ratchet list is equal for the reference and the candidate"
	@echo "  make port-equal-all Compare them for the whole corpus (REFERENCE, CANDIDATE, OPTIONS)"
	@echo "  make port-gate     Measure both for the record of a gate (REFERENCE, CANDIDATE, OPTIONS)"
	@echo "  make port-status   Print the lines of Rust in each state of the port, and the share of equal pairs"
	@echo "  make port-ledger-check Check that each file in src/ has an entry in the ledger of the port"
	@echo "  make port-tables   Write the tables and the nodes of the Rust compiler as Liyana source for the new compiler"
	@echo "  make port-tables-check Check that this source is what the Rust compiler has"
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
	@echo "  make team-check      Check the Liyana coordinator and offline adapters"
	@echo "  make team-managed-check  Require real host isolation and all five eight-worker rounds"
	@echo "  make agent-pairs-check  Test a pair of projects in Liyana and Rust (AGENT_PAIR), without an agent"
	@echo "  make agent-pairs-check-nightly The same with all pairs and with recorded runs"
	@echo "  make packages-check  Build the packages of scripts/ci/packages.txt with this compiler (network)"
	@echo "  make last-release-check Check and build the examples of the last release with this compiler"
	@echo "  make packages-update The same, and write the list of their proved places"
	@echo "  make test-tsan     Run the thread tests with ThreadSanitizer (nightly)"
	@echo "  make integration-harness-offline Run offline external protocol harness gate"
	@echo "  make integration-harness-live Run live external protocol harness gate (opt-in)"
	@echo "  make no-null-lint  Ensure the sources do not use null semantics"
	@echo "  make cli-smoke     End-to-end CLI smoke test"
	@echo "  make docs-check    Validate docs, schema artifacts, every code block, links and the grammar"
	@echo "  make repro-check   Verify deterministic reproducibility manifest pipeline"
	@echo "  make security-audit Run release security audit checks"
	@echo "  make release-preflight Run all release readiness checks"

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

check: build test-unit test-golden test-exec test-std-and-cli test-e7 test-e8 test-e9 intrinsic-placeholder-guard test-command-style-guard verify-intrinsics std-doc-check examples-check examples-run examples-leak-check examples-asan-check examples-tsan-check memory-fuzz memory-soak memory-speed memory-counts cached-builds ownership-check checks-gate proofs-check agent-tasks-check agent-pairs-check team-check port-ledger-check port-tables-check port-rules-check port-names-check port-build port-test port-equal integration-harness-offline no-null-lint cli-smoke docs-check security-audit repro-check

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
		LIYANA_EXEC_TEST_OPT_LEVEL=$$level $(CARGO) test --locked --test execution_tests$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",) || exit 1; \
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
CORPUS_TESTS = test-unit test-golden test-exec test-std-and-cli test-e7 test-e8 test-e9 solver-check debugger-check docs-check
$(CORPUS_TESTS): export LIYANA_RECORD_CORPUS ?= $(CURDIR)/target/port-corpus

port-corpus-check-after-tests: $(CORPUS_TESTS)
	$(MAKE) port-corpus-check

port-corpus-check:
	python3 scripts/port/corpus_tests.py
	python3 scripts/port/corpus.py check

# The candidate: the compiler in compiler/liyanac/, built with the reference.
PORT_CANDIDATE := target/port/liyanac

port-build:
	@mkdir -p $(dir $(PORT_CANDIDATE))
	$(COPY_LIYANA) && "$$liyana" build compiler/liyanac/tools/liyanac --release -o $(PORT_CANDIDATE)

port-test:
	$(COPY_LIYANA) && "$$liyana" test compiler/liyanac

port-rules-check:
	$(COPY_LIYANA) && LIYANA="$$liyana" python3 scripts/port/candidate_tests.py \
		&& python3 scripts/port/candidate.py rules --liyana "$$liyana"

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
	$(COPY_LIYANA) && python3 scripts/port/equal.py list --reference "$(or $(REFERENCE),$$liyana)" \
		--candidate "$(or $(CANDIDATE),$(PORT_CANDIDATE))" $(PORT_LIMITS) $(OPTIONS)

# The numbers for the record of a gate, for example docs/selfhost/s1-result.md. Both compilers
# have to be release builds, and nothing else may run on the machine.
port-gate: $(if $(CANDIDATE),,port-build)
	@test -n "$(REFERENCE)" || { echo "port-gate: needs REFERENCE=<release build of liyana>" >&2; exit 2; }
	$(COPY_LIYANA) && python3 scripts/port/gate.py --reference "$(REFERENCE)" \
		--candidate "$(or $(CANDIDATE),$(PORT_CANDIDATE))" $(OPTIONS)

port-equal-all:
	$(COPY_LIYANA) && python3 scripts/port/equal.py all --reference "$(or $(REFERENCE),$$liyana)" \
		--candidate "$(or $(CANDIDATE),$(PORT_CANDIDATE))" $(OPTIONS)

# TEST=ownership_tests: only the tests of tests/ownership_tests.rs. TEST=lib: only those of src/.
# TEST=none: no test, for a new or removed source file.
port-corpus:
	CARGO="$(CARGO)" python3 scripts/port/corpus.py update$(if $(TEST), --test "$(TEST)",)

# The state of each file in src/: `python3 scripts/port/ledger.py set` changes an entry.
port-ledger-check:
	python3 scripts/port/ledger_tests.py
	python3 scripts/port/ledger.py check

port-status:
	@python3 scripts/port/ledger.py status

# The tables and the nodes that both compilers share, as Liyana source in compiler/liyanac/libs/.
port-tables:
	$(COPY_LIYANA) && python3 scripts/port/tables.py write --liyana "$$liyana"

port-tables-check:
	$(COPY_LIYANA) && LIYANA="$$liyana" python3 scripts/port/tables_tests.py \
		&& python3 scripts/port/tables.py check --liyana "$$liyana"

solver-check:
	CARGO="$(CARGO)" ./scripts/ci/solver-check.sh

debugger-check:
	CARGO="$(CARGO)" ./scripts/ci/debugger-check.sh

test-e8-nightly-fuzz:
	$(CARGO) test --locked --test e8_fuzz_tests -- --ignored

test-tsan: export LIYANA_TSAN := 1
test-tsan: export TSAN_OPTIONS := halt_on_error=1:abort_on_error=0:exitcode=66
test-tsan:
	$(CARGO) test --locked --test execution_tests -- $(THREAD_TESTS)$(if $(EXEC_TEST_THREADS), --test-threads="$(EXEC_TEST_THREADS)",)
	$(CARGO) test --locked --test handle_cleanup_tests --test memory_management_tests --test generic_map_tests --test panic_cleanup_tests --test panic_catch_tests$(if $(EXEC_TEST_THREADS), -- --test-threads="$(EXEC_TEST_THREADS)",)

test-e9:
	$(CARGO) test --locked --test e9_release_ops_tests --test release_files_tests

intrinsic-placeholder-guard:
	python3 scripts/ci/intrinsic_placeholder_guard.py

test-command-style-guard:
	python3 scripts/ci/test_command_style_guard.py
	python3 scripts/ci/liyana_names_tests.py

verify-intrinsics:
	@set -e; \
	tmp_dir="$$(mktemp -d "$${TMPDIR:-/tmp}/liyana-verify-intrinsics.XXXXXX")"; \
	trap 'rm -rf "$$tmp_dir"' EXIT; \
	$(COPY_LIYANA); \
	"$$liyana" verify-intrinsics std --json >"$$tmp_dir/report.json"; \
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

# The front end takes most of the time, so this uses a release build. The time grows with the
# cases in a program, so 25 cases keep each build far from the time limit, also on a slow
# machine of GitHub. One of 20 programs has normal builds, the same number as with 100 cases
# and one of five.
memory-fuzz-nightly:
	$(CARGO) build --locked --release --bin liyana
	python3 scripts/ci/memory-fuzz.py --liyana target/release/liyana --batch 25 --normal-every 20 --parts-every 5 \
		--first-seed "$(MEMORY_FUZZ_FIRST_SEED)" --count "$(MEMORY_FUZZ_COUNT)" \
		--output target/e8/memory-fuzz
	python3 scripts/ci/memory-fuzz.py --liyana target/release/liyana --batch 25 --normal-every 20 --parts-every 5 --panics calls \
		--first-seed "$(MEMORY_FUZZ_FIRST_SEED)" --count "$$(( $(MEMORY_FUZZ_COUNT) / 10 ))" \
		--output target/e8/memory-fuzz
	python3 scripts/ci/memory-fuzz.py --liyana target/release/liyana --batch 25 --normal-every 20 --parts-every 5 --panics drops \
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
	python3 scripts/ci/edit_builds_tests.py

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

# With LIYANA_CHECK_PROOFS=1, a program keeps the checks that the compiler proves, and says that
# the proof is wrong when one of them fails.
proofs-check:
	python3 scripts/ci/proofs-gate.py
	python3 scripts/ci/proof-fuzz.py

proofs-check-nightly:
	$(CARGO) build --locked --release --bin liyana
	python3 scripts/ci/proofs-gate.py --liyana target/release/liyana --compare
	python3 scripts/ci/proof-fuzz.py --liyana target/release/liyana --compare \
		--output target/e8/proof-fuzz \
		--first-seed "$(PROOF_FUZZ_FIRST_SEED)" --count "$(PROOF_FUZZ_COUNT)"
	LIYANA_CHECK_PROOFS=1 $(MAKE) test-exec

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

# Both targets use the same compiler copy throughout the run. Only
# team-managed-check qualifies the kernel's process boundary.
.PHONY: team-check team-managed-check
team-check team-managed-check:
	$(COPY_LIYANA) && $(MAKE) -C packages/team \
	    LIYANA="$(CURDIR)/$$liyana" BIN="$(CURDIR)/target/tmp/$@/liyana-team" \
	    TEAM_MATRIX_REPORT="$(CURDIR)/target/tmp/$@/schedules" $(patsubst team-%,%,$@)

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

release-preflight: ci repro-check security-audit

docs-check:
	$(CARGO) test --locked --test doc_code_blocks_tests
	$(CARGO) test --locked --test grammar_conformance_tests
	$(CARGO) test --locked --test doc_links_tests
	@test -f docs/spec.md
	@test -f docs/selfhost/README.md
	@test -f docs/ir-schema.md
	@test -f docs/id-allocation.md
	@test -f docs/agent-recipes/capabilities.md
	@test -f docs/diagnostic-codes.md
	@test -f docs/cli-contract.md
	@test -f docs/sarif.md
	@test -f docs/ide-integration.md
	@test -f docs/llvm-backend.md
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
	@test -f docs/compatibility-migration-policy.md
	@python3 scripts/release/release_files.py open >/dev/null
	@test -f docs/std-api-baseline.json
	@python3 -m json.tool docs/diagnostics.schema.json >/dev/null
	@python3 -m json.tool docs/agent-tooling/schemas/parse-response.schema.json >/dev/null
	@python3 -m json.tool docs/agent-tooling/schemas/check-response.schema.json >/dev/null
	@python3 -m json.tool docs/agent-tooling/schemas/build-response.schema.json >/dev/null
	@python3 -m json.tool docs/agent-tooling/schemas/fix-response.schema.json >/dev/null
	@python3 -m json.tool docs/agent-tooling/schemas/testgen-response.schema.json >/dev/null
	@python3 -m json.tool docs/release/compatibility-matrix.json >/dev/null
	@python3 -m json.tool docs/security-ops/tls-policy.v1.json >/dev/null
	@grep -Fq "fn tcp_send(stream: TcpStream, payload: Bytes) -> Result[Int, NetError] effects { net }" docs/io-api-reference.md
	@grep -Fq "fn tcp_recv(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net }" docs/io-api-reference.md
	@grep -Fq "fn udp_send_to(socket: UdpSocket, addr: String, payload: Bytes) -> Result[Int, NetError] effects { net }" docs/io-api-reference.md
	@grep -Fq "fn tcp_send(stream: TcpStream, payload: Bytes) -> Result[Int, NetError] effects { net }" docs/io-runtime/net-time-rand.md
	@grep -Fq "fn tcp_recv(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net }" docs/io-runtime/net-time-rand.md
	@grep -Fq "fn udp_send_to(socket: UdpSocket, addr: String, payload: Bytes) -> Result[Int, NetError] effects { net }" docs/io-runtime/net-time-rand.md
	@grep -Fq "async_wait_string(op, timeout_ms) -> Result[Bytes, NetError]" docs/async-event-loop.md
	@grep -Fq "Timeout => Bytes { data: \"\" }" docs/io-runtime/lifecycle-playbook.md
	@if [ "$${LIYANA_REQUIRE_PROTOCOL_EXAMPLES:-0}" = "1" ]; then \
		test -f docs/agent-recipes/secure-postgres-tls-scram-loop.md; \
		test -f docs/security-ops/postgres-tls-scram-replay.v1.json; \
		python3 -m json.tool docs/security-ops/postgres-tls-scram-replay.v1.json >/dev/null; \
	fi
	@grep -q "liyana init" README.md
	@grep -q "liyana check" README.md
	@grep -q "liyana fmt" README.md
	@grep -q "liyana ir" README.md
	@grep -q "liyana ir-migrate" README.md
	@grep -q "liyana migrate" README.md
	@grep -q "liyana build" README.md
	@grep -q "liyana lock" README.md
	@grep -q "liyana doc" README.md
	@grep -q "liyana explain" README.md
	@grep -q "liyana lsp" README.md
	@grep -q "liyana daemon" README.md
	@grep -q "liyana test" README.md
	@grep -q "liyana run" README.md
	@grep -q "liyana contract" README.md
	@grep -q "docs/agent-recipes/rest-services.md" README.md
	@$(CARGO) test --locked --test agent_recipe_tests tutorial_chapters_and_agent_steps_contract_is_deterministic -- --exact
	@$(CARGO) test --locked --test agent_recipe_tests std_api_docs_explain_human_and_machine_readable_outputs -- --exact
	@$(CARGO) test --locked --test agent_recipe_tests std_api_docs_test_commands_generate_expected_files_for_module_and_std_inputs -- --exact
	@set -e; $(COPY_LIYANA); \
	"$$liyana" std-compat --check --baseline docs/std-api-baseline.json >/dev/null
	python3 scripts/release/release_ops.py policy
	python3 scripts/release/last_release_tests.py
	python3 scripts/release/rename_baseline_tests.py
	python3 scripts/release/last_release.py removals

# The language has no `null`. A comment may name it, for example the one of JSON.
no-null-lint:
	@if matches="$$(rg -n --glob '*.{liy,aic}' --glob '!examples/ops/migration_v1_to_v2/**' '\bnull\b' examples std tests/golden | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//')"; then \
		echo "forbidden 'null' token found in Liyana source files:" >&2; \
		printf '%s\n' "$$matches" >&2; \
		exit 1; \
	fi
