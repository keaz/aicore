ROOT := $(abspath ../..)
LIYANA ?= $(ROOT)/target/debug/liyana
BIN ?= $(ROOT)/target/debug/liyana-team

# Make splits targets and prerequisites before the shell sees any quotes.
# Escape spaces only in those lists. Keep the original paths for recipes.
empty :=
space := $(empty) $(empty)
make_path = $(subst $(space),\$(space),$(1))
team_target := $(call make_path,$(BIN))

.PHONY: all check managed-check load installed-check codex-local-check
all: $(team_target)

managed-check: export TEAM_REQUIRE_ISOLATION=1
managed-check: export TEAM_MATRIX_REPORT ?= $(ROOT)/target/tmp/team-managed-check/schedules
managed-check: check
	python3 -B tests/verify_matrix.py "$(TEAM_MATRIX_REPORT)"

native/host.o: native/host.c
	$(CC) -std=c11 -O2 -Wall -Wextra -Werror -c "$<" -o "$@"

$(team_target): $(wildcard src/*.liy) liyana.toml $(call make_path,$(LIYANA)) native/host.o
	"$(LIYANA)" build . -o "$@"

check: $(team_target)
	"$(LIYANA)" test .
	LIYANA="$(LIYANA)" TEAM="$(BIN)" python3 -B -m unittest discover -s tests -v

load: $(team_target)
	LIYANA="$(LIYANA)" TEAM="$(BIN)" TEAM_REQUIRE_ISOLATION=1 python3 -B tests/load.py $(LOAD_ARGS)

# Opt in with the pinned Codex CLI on macOS. No model or gateway.
codex-local-check: $(team_target)
	LIYANA="$(LIYANA)" TEAM="$(BIN)" TEAM_REQUIRE_ISOLATION=1 python3 -B tests/installed_codex.py

# Opt in locally on a Mac with both pinned CLIs. No provider accounts.
installed-check: $(team_target)
	@set -eu; \
	    export LIYANA="$(LIYANA)" TEAM="$(BIN)" TEAM_REQUIRE_ISOLATION=1; \
	    mkdir -p "$(ROOT)/target/tmp"; \
	    reports="$$(mktemp -d "$(ROOT)/target/tmp/team-offline.XXXXXX")"; \
	    printf 'Offline trial directory %s\n' "$$reports"; \
	    python3 -B tests/installed_clients.py --rounds 3 > "$$reports/groups.jsonl"; \
	    python3 -B tests/installed_restart.py > "$$reports/restarts.jsonl"; \
	    "$(BIN)" verify-offline "$$reports/groups.jsonl" "$$reports/restarts.jsonl"
