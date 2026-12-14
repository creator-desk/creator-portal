BIN := creator-portal
CARGO ?= cargo

.PHONY: build release test web-test site lint fmt fmt-check clean install deps smoke verify dev

# Every target that produces a binary signs it (cli-common's dev-sign.sh),
# so its code identity stays stable between builds: the Keychain's grant for
# the phone copy's Google sign-in is to that identity, and macOS sees no new
# program on every build.
build: SIGN_TARGET = target/debug/$(BIN)
build:
	$(CARGO) build
	@$(SIGN)

release: SIGN_TARGET = target/release/$(BIN)
release:
	$(CARGO) build --release
	@$(SIGN)

test:
	$(CARGO) test --locked

# The page's own logic (honesty rules, the model, addresses, chart gaps),
# with Node's built-in test runner: no packages.
web-test:
	node --test tests/web/*.test.mjs

# The phone page (site/), as Pages publishes it. Set GOOGLE_WEB_CLIENT_ID to
# sign in from it.
site:
	rm -rf target/site
	node site/build.mjs target/site

lint:
	$(CARGO) clippy --all-targets --locked -- -D warnings

fmt:
	$(CARGO) fmt

fmt-check:
	$(CARGO) fmt --check

clean:
	$(CARGO) clean

deps:
	$(CARGO) fetch

# `--locked` builds from Cargo.lock, the versions the tests and audit ran on.
install: SIGN_TARGET = $${CARGO_INSTALL_ROOT:-$$HOME/.cargo}/bin/$(BIN)
install:
	$(CARGO) install --path . --locked --force
	@$(SIGN)
	@# A running server agent keeps the old binary until it restarts.
	@if launchctl print gui/$$(id -u)/com.piekstra.creator-portal.serve >/dev/null 2>&1; then \
		launchctl kickstart -k gui/$$(id -u)/com.piekstra.creator-portal.serve \
		&& echo "restarted the server agent on the new binary"; fi

dev: SIGN_TARGET = target/debug/$(BIN)
dev:
	$(CARGO) build
	@$(SIGN)

# Offline smoke test: a fresh data directory and config under target/, and a
# PATH with no platform CLI on it, so nothing reads the owner's store or
# calls a platform.
SMOKE := $(CURDIR)/target/smoke-$(shell date +%s)
HERMETIC := CREATOR_PORTAL_DATA=$(SMOKE)/data CREATOR_PORTAL_CONFIG=$(SMOKE)/config.json PATH=/usr/bin:/bin
smoke: build
	@mkdir -p $(SMOKE)
	@./target/debug/$(BIN) --version >/dev/null
	@./target/debug/$(BIN) info >/dev/null
	@./target/debug/$(BIN) completions bash >/dev/null
	@$(HERMETIC) ./target/debug/$(BIN) config show --json >/dev/null
	@$(HERMETIC) ./target/debug/$(BIN) snapshot --json | grep -q '"state": "missing"' \
		|| { echo "smoke: a snapshot without platform CLIs did not report them missing"; exit 1; }
	@$(HERMETIC) ./target/debug/$(BIN) status --json >/dev/null
	@$(HERMETIC) ./target/debug/$(BIN) reply youtube v c hi --json </dev/null >/dev/null 2>&1; \
		test $$? -eq 6 || { echo "smoke: a reply that cannot ask did not exit 6"; exit 1; }
	@for c in serve snapshot status designs posts history reception calendar inbox reply link release \
		backup "schedule install" "schedule remove" "schedule status" "config show" "config path" \
		publish "publish status" "publish schedule install" "publish schedule remove" \
		"publish schedule status" "serve agent install" "serve agent remove" "serve agent status" \
		"drive login" "drive status" "drive logout" "drive folder create" \
		"config set" "ledger list" "ledger add" "ledger remove" completions info; do \
		./target/debug/$(BIN) $$c --help >/dev/null || exit 1; done
	@echo "smoke ok"

verify: fmt-check lint test web-test smoke

define SIGN
if [ -x "$$HOME/Dev/cli-common/scripts/dev-sign.sh" ]; then \
	"$$HOME/Dev/cli-common/scripts/dev-sign.sh" "$(SIGN_TARGET)"; \
else echo "cli-common/scripts/dev-sign.sh not found — $(SIGN_TARGET) left ad-hoc signed"; fi
endef
