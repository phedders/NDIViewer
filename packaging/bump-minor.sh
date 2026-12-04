#!/usr/bin/env bash
# Increment the minor version (X.Y.Z -> X.(Y+1).0) and synchronise metadata.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$("${ROOT}/packaging/version.sh")"

IFS=. read -r MAJOR MINOR PATCH <<< "${VERSION}"
if ! [[ "${MAJOR}" =~ ^[0-9]+$ && "${MINOR}" =~ ^[0-9]+$ && "${PATCH}" =~ ^[0-9]+$ ]]; then
    echo "invalid version: ${VERSION}" >&2
    exit 1
fi

NEXT="${MAJOR}.$((MINOR + 1)).0"
printf '%s\n' "${NEXT}" > "${ROOT}/VERSION.txt"
"${ROOT}/packaging/sync-version.sh"
echo "minor version bumped: ${VERSION} -> ${NEXT}"
