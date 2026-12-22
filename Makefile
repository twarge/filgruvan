SHELL := /bin/bash

# Filgruvan
#
#   make             build the server and the Mac app (Release)
#   make test        run every test, of the server and of the Mac app
#   make test-live   run the driver's tests against a development server
#   make dev         run a server to try things on, with a stand-in for Pocket ID
#   make server      build the server alone, on a Mac or on Linux
#   make app         build the Mac app alone and print where it is
#   make project     remake the Xcode project from mac/project.yml (needs xcodegen)
#   make clean

XCODE := xcodebuild -project mac/Filgruvan.xcodeproj -scheme Filgruvan

.PHONY: all server app test test-server test-app test-live dev project clean

all: server app

server:
	cd server && cargo build --release
	@echo "Server: $(CURDIR)/server/target/release/filgruvan"

app:
	set -o pipefail; $(XCODE) -configuration Release build 2>&1 | grep -E "^\*\*|error:"
	@echo "App: $$($(XCODE) -configuration Release -showBuildSettings 2>/dev/null \
		| awk '/ BUILT_PRODUCTS_DIR =/{print $$3; exit}')/Filgruvan.app"

test: test-server test-app test-live

test-server:
	cd server && cargo test

test-app:
	set -o pipefail; $(XCODE) test 2>&1 | grep -E "^\*\*|error:|✘|Test run"

test-live:
	scripts/test-live.sh

dev:
	cd server && cargo run --example dev

project:
	cd mac && xcodegen

clean:
	cd server && cargo clean
	$(XCODE) clean
