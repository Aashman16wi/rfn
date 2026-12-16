# Build, check and install rfn.
#
# The commands:
#   make install   build the program and put it in ~/.local/bin
#   make check     everything that CI does
#   make suites    the terminal tests
#   make release   prepare a release (nothing is pushed without --push)
#
# The tests need pyte:  python3 -m pip install pyte

CARGO ?= cargo
PYTHON ?= python3
PREFIX ?= $(HOME)/.local
BIN := $(PREFIX)/bin/rfn

.PHONY: all build install check fmt clippy test suites release clean help

all: build

build:
	$(CARGO) build --release

## Put the new program where the shell finds it.
install: build
	install -Dm755 target/release/rfn $(BIN)
	@echo "rfn is now at $(BIN)"
	@$(BIN) --version

## Everything that CI does.
check: fmt clippy test suites

fmt:
	$(CARGO) fmt --all -- --check

clippy:
	$(CARGO) clippy -- -D warnings

test:
	$(CARGO) test

## The terminal tests.
suites: build
	RFN_BIN=$(CURDIR)/target/release/rfn $(PYTHON) tests/pty_suite.py
	RFN_BIN=$(CURDIR)/target/release/rfn $(PYTHON) tests/edge_suite.py
	RFN_BIN=$(CURDIR)/target/release/rfn $(PYTHON) tests/features_suite.py
	RFN_BIN=$(CURDIR)/target/release/rfn $(PYTHON) tests/scroll_suite.py

## Prepare a release. Nothing is pushed without --push.
release:
	./scripts/release.sh

clean:
	$(CARGO) clean

help:
	@grep -E '^##|^[a-z-]+:' Makefile | sed 's/:.*//'
