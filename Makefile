SWIFT_FLAGS ?= --disable-sandbox --cache-path .build/cache -Xswiftc -module-cache-path -Xswiftc .build/module-cache
PREFIX ?= $(HOME)/.local

.PHONY: build app release debug-app install clean
build:
	sh scripts/build-daemon.sh release
	swift build -c release $(SWIFT_FLAGS)
app:
	sh scripts/package-app.sh release
release:
	python3 scripts/package-release.py
debug-app:
	sh scripts/package-app.sh debug
install: build
	install -d "$(DESTDIR)$(PREFIX)/bin"
	BIN=$$(swift build -c release --show-bin-path $(SWIFT_FLAGS)) && \
		install -m 755 "$$BIN/northstar-cli" "$(DESTDIR)$(PREFIX)/bin/northstar"
clean:
	swift package clean

# Test targets, present in the development repository only.
-include BuildSupport/dev.mk
