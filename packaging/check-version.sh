#!/usr/bin/env bash
# Verify that VERSION.txt and the packaging metadata agree.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$("${ROOT}/packaging/version.sh")"

fail() {
    echo "version check failed: $*" >&2
    echo "run ./packaging/sync-version.sh to update the packaging metadata" >&2
    exit 1
}

cargo_version="$(awk -F'"' '
    /^\[package\]/ { in_package = 1; next }
    /^\[/ { in_package = 0 }
    in_package && /^version[[:space:]]*=/ { print $2; exit }
' "${ROOT}/Cargo.toml")"

lock_version="$(awk '
    /^name = "ndi-viewer"/ { found = 1; next }
    found && /^version = / { gsub(/"/, "", $3); print $3; exit }
' "${ROOT}/Cargo.lock")"

spec_version="$(awk '/^Version:/ { print $2; exit }' "${ROOT}/packaging/rpm/ndi-viewer.spec")"
deb_version="$(sed -n '1s/^ndi-viewer (\([^)]*\)).*/\1/p' "${ROOT}/debian/changelog")"

[[ "${cargo_version}" == "${VERSION}" ]] \
    || fail "Cargo.toml has ${cargo_version}, VERSION.txt has ${VERSION}"
[[ "${lock_version}" == "${VERSION}" ]] \
    || fail "Cargo.lock has ${lock_version}, VERSION.txt has ${VERSION}"
[[ "${spec_version}" == "${VERSION}" ]] \
    || fail "RPM spec has ${spec_version}, VERSION.txt has ${VERSION}"
[[ "${deb_version}" == "${VERSION}-1" ]] \
    || fail "debian/changelog has ${deb_version}, expected ${VERSION}-1"

echo "version ${VERSION} is consistent (Cargo, Cargo.lock, deb, rpm)"
