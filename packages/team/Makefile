ROOT := $(abspath ../..)
LIYANA ?= $(ROOT)/target/debug/liyana
BIN ?= $(ROOT)/target/debug/liyana-team

.PHONY: all check
all: $(BIN)

$(BIN): $(wildcard src/*.liy) liyana.toml $(LIYANA)
	"$(LIYANA)" build . -o "$@"

check: $(BIN)
	LIYANA="$(LIYANA)" TEAM="$(BIN)" python3 -B -m unittest discover -s tests -v
