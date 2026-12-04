#!/usr/bin/env bash
# Create an SRPM from the current source tree.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SPEC="${ROOT}/packaging/rpm/ndi-viewer.spec"
TOPDIR="${ROOT}/build/rpmbuild"

if ! command -v rpmbuild >/dev/null 2>&1; then
    echo "rpmbuild not found; install rpm-build" >&2
    exit 1
fi

"${ROOT}/packaging/check-version.sh"
TARBALL="$("${ROOT}/packaging/make-source-tarball.sh" | tail -n 1)"

mkdir -p "${TOPDIR}"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS}
cp "${TARBALL}" "${TOPDIR}/SOURCES/"
cp "${SPEC}" "${TOPDIR}/SPECS/"

rpmbuild -bs "${TOPDIR}/SPECS/ndi-viewer.spec" --define "_topdir ${TOPDIR}"

SRPM="$(find "${TOPDIR}/SRPMS" -maxdepth 1 -type f -name '*.src.rpm' -printf '%T@ %p\n' | sort -n | tail -n 1 | cut -d' ' -f2-)"
echo "${SRPM}"
