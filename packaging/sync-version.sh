#!/usr/bin/env bash
# Update Cargo.toml, Cargo.lock, debian/changelog and the RPM spec from
# VERSION.txt. Run this after changing VERSION.txt.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$("${ROOT}/packaging/version.sh")"

# Cargo.toml (only the [package] version, not dependency versions).
sed -i -E "0,/^version = \"[^\"]+\"/s//version = \"${VERSION}\"/" "${ROOT}/Cargo.toml"

# Cargo.lock records the local package version too. Update only the
# ndi-viewer package block, without touching dependency versions or needing
# network access.
awk -v version="${VERSION}" '
    /^name = "ndi-viewer"$/ { print; in_package = 1; next }
    in_package && /^version = / { print "version = \"" version "\""; in_package = 0; next }
    { print }
' "${ROOT}/Cargo.lock" > "${ROOT}/Cargo.lock.tmp"
mv "${ROOT}/Cargo.lock.tmp" "${ROOT}/Cargo.lock"

# RPM spec.
sed -i -E "s/^Version:[[:space:]]+.*/Version:        ${VERSION}/" \
    "${ROOT}/packaging/rpm/ndi-viewer.spec"

# Debian changelog. Add a new entry when the top version differs, but keep
# this script idempotent.
deb_version="$(sed -n '1s/^ndi-viewer (\([^)]*\)).*/\1/p' "${ROOT}/debian/changelog")"
if [[ "${deb_version}" != "${VERSION}-1" ]]; then
    if command -v dch >/dev/null 2>&1; then
        (
            cd "${ROOT}"
            DEBEMAIL="${DEBEMAIL:-maintainers@example.com}" \
            DEBFULLNAME="${DEBFULLNAME:-ndi-viewer maintainers}" \
                dch --newversion "${VERSION}-1" --distribution unstable \
                    "New upstream release ${VERSION}."
        )
    else
        sed -i -E "0,/^ndi-viewer \([^)]*\)/s//ndi-viewer (${VERSION}-1)/" \
            "${ROOT}/debian/changelog"
    fi
fi

echo "synced packaging metadata to version ${VERSION}"
"${ROOT}/packaging/check-version.sh"
