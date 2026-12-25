SHELL := /bin/bash

# Filgruvan
#
#   make             build the server and the Mac app (Release)
#   make test        run server and client tests
#   make test-web    test sharing in headless Chrome or Chromium
#   make test-live   run the driver's tests against a development server
#   make dev         run a server to try things on, with a stand-in for Pocket ID
#   make server      build the server alone, on a Mac or on Linux
#   make linux       build the Linux client, on Linux
#   make test-linux  run the Linux client's tests
#   make app         build the Mac app alone and print where it is
#   make project     remake the Xcode project from mac/project.yml (needs xcodegen)
#   make clean

XCODE := xcodebuild -project mac/Filgruvan.xcodeproj -scheme Filgruvan

.PHONY: all server linux app test test-server test-linux test-app test-live test-web dev project clean

all: server app

server:
	cd server && cargo build --release
	@echo "Server: $(CURDIR)/server/target/release/filgruvan"

linux:
	cd linux && cargo build --release
	@echo "Client: $(CURDIR)/linux/target/release/filer"

app:
	set -o pipefail; $(XCODE) -configuration Release build 2>&1 | grep -E "^\*\*|error:"
	@echo "App: $$($(XCODE) -configuration Release -showBuildSettings 2>/dev/null \
		| awk '/ BUILT_PRODUCTS_DIR =/{print $$3; exit}')/Filgruvan.app"

test: test-server test-linux test-app test-live

test-server:
	cd server && cargo test

test-linux:
	cd linux && cargo test

test-web:
	python3 scripts/test-web.py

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
	cd linux && cargo clean
	$(XCODE) clean
