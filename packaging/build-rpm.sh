#!/usr/bin/env bash
# Build a binary RPM from a freshly generated SRPM.
#
# On a non-RPM host (for example Debian) the BuildRequires cannot be resolved
# from the local RPM database, so this script passes --nodeps by default.
# Set RPM_CHECK_DEPS=1 on a real RPM build host to enforce them.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TOPDIR="${ROOT}/build/rpmbuild"

if ! command -v rpmbuild >/dev/null 2>&1; then
    echo "rpmbuild not found; install rpm-build" >&2
    exit 1
fi

SRPM="$("${ROOT}/packaging/build-srpm.sh" | tail -n 1)"
ARGS=(--rebuild "${SRPM}" --define "_topdir ${TOPDIR}")
if [[ "${RPM_CHECK_DEPS:-0}" != "1" ]]; then
    ARGS+=(--nodeps)
fi

rpmbuild "${ARGS[@]}"

RPM="$(find "${TOPDIR}/RPMS" -type f -name '*.rpm' -printf '%T@ %p\n' | sort -n | tail -n 1 | cut -d' ' -f2-)"
echo "${RPM}"
