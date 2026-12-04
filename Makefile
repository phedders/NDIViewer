PREFIX ?= /usr/local
DESTDIR ?=

VERSION := $(shell tr -d '[:space:]' < VERSION.txt)

.PHONY: all build test check-version bump-minor rebuild deb srpm rpm android-apk android-tv-apk android-apks android-release android-tv-release android-releases sync-version install clean clean-pkg

all: build

build:
	cargo build --release --locked

test:
	cargo test --locked

check-version:
	./packaging/check-version.sh

bump-minor:
	./packaging/bump-minor.sh

# Rebuild every distributable artifact under one new minor version.
rebuild: bump-minor deb rpm android-releases

deb: check-version
	./packaging/build-deb.sh

srpm: check-version
	./packaging/build-srpm.sh

rpm: check-version
	./packaging/build-rpm.sh

android-apk: check-version
	cd android && VARIANT=phone ./build-apk.sh

android-tv-apk: check-version
	cd android && VARIANT=tv ./build-apk.sh

android-apks: android-apk android-tv-apk

android-release: check-version
	cd android && BUILD_TYPE=release VARIANT=phone ./build-apk.sh

android-tv-release: check-version
	cd android && BUILD_TYPE=release VARIANT=tv ./build-apk.sh

android-releases: android-release android-tv-release

sync-version:
	./packaging/sync-version.sh

install: build
	install -Dm755 target/release/ndi-viewer $(DESTDIR)$(PREFIX)/bin/ndi-viewer
	install -Dm644 packaging/ndi-viewer.desktop $(DESTDIR)$(PREFIX)/share/applications/ndi-viewer.desktop
	install -Dm644 packaging/ndi-viewer.svg $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/ndi-viewer.svg
	install -Dm644 packaging/ndi-viewer.1 $(DESTDIR)$(PREFIX)/share/man/man1/ndi-viewer.1

clean-pkg:
	rm -rf build
	rm -f ../ndi-viewer_*.deb ../ndi-viewer_*.buildinfo ../ndi-viewer_*.changes

clean:
	cargo clean
	$(MAKE) clean-pkg
