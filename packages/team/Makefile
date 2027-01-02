ROOT := $(abspath ../..)
LIYANA ?= $(ROOT)/target/debug/liyana
BIN ?= $(ROOT)/target/debug/liyana-team

.PHONY: all check managed-check load installed-check codex-local-check
all: $(BIN)

managed-check: export TEAM_REQUIRE_ISOLATION=1
managed-check: export TEAM_MATRIX_REPORT ?= $(ROOT)/target/tmp/team-managed-check/schedules
managed-check: check
	python3 -B tests/verify_matrix.py "$(TEAM_MATRIX_REPORT)"

native/host.o: native/host.c
	$(CC) -std=c11 -O2 -Wall -Wextra -Werror -c "$<" -o "$@"

$(BIN): $(wildcard src/*.liy) liyana.toml $(LIYANA) native/host.o
	"$(LIYANA)" build . -o "$@"

check: $(BIN)
	"$(LIYANA)" test .
	LIYANA="$(LIYANA)" TEAM="$(BIN)" python3 -B -m unittest discover -s tests -v

load: $(BIN)
	LIYANA="$(LIYANA)" TEAM="$(BIN)" TEAM_REQUIRE_ISOLATION=1 python3 -B tests/load.py $(LOAD_ARGS)

# Opt in with the pinned Codex CLI on macOS. No model or gateway.
codex-local-check: $(BIN)
	LIYANA="$(LIYANA)" TEAM="$(BIN)" TEAM_REQUIRE_ISOLATION=1 python3 -B tests/installed_codex.py

# Opt in locally on a Mac with both pinned CLIs. No provider accounts.
installed-check: $(BIN)
	@set -eu; \
	    export LIYANA="$(LIYANA)" TEAM="$(BIN)" TEAM_REQUIRE_ISOLATION=1; \
	    mkdir -p "$(ROOT)/target/tmp"; \
	    reports="$$(mktemp -d "$(ROOT)/target/tmp/team-offline.XXXXXX")"; \
	    printf 'Offline trial directory %s\n' "$$reports"; \
	    python3 -B tests/installed_clients.py --rounds 3 > "$$reports/groups.jsonl"; \
	    python3 -B tests/installed_restart.py > "$$reports/restarts.jsonl"; \
	    "$(BIN)" verify-offline "$$reports/groups.jsonl" "$$reports/restarts.jsonl"
