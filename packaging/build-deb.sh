#!/usr/bin/env bash
# Build a binary Debian package with dpkg-buildpackage.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if ! command -v dpkg-buildpackage >/dev/null 2>&1; then
    echo "dpkg-buildpackage not found; install dpkg-dev and debhelper" >&2
    exit 1
fi

"${ROOT}/packaging/check-version.sh"
cd "${ROOT}"

dpkg-buildpackage -b -us -uc "$@"

echo
echo "Debian package(s) written to $(dirname "${ROOT}"):"
find "$(dirname "${ROOT}")" -maxdepth 1 -name 'ndi-viewer*.deb' -printf '  %p\n' | sort
