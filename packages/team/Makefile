ROOT := $(abspath ../..)
LIYANA ?= $(ROOT)/target/debug/liyana
BIN ?= $(ROOT)/target/debug/liyana-team

.PHONY: all check
all: $(BIN)

native/host.o: native/host.c
	$(CC) -std=c11 -O2 -Wall -Wextra -Werror -c "$<" -o "$@"

$(BIN): $(wildcard src/*.liy) liyana.toml $(LIYANA) native/host.o
	"$(LIYANA)" build . -o "$@"

check: $(BIN)
	"$(LIYANA)" test .
	LIYANA="$(LIYANA)" TEAM="$(BIN)" python3 -B -m unittest discover -s tests -v
