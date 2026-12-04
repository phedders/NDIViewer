#!/usr/bin/env bash
# Print the project version from VERSION.txt after validating it.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$(tr -d '[:space:]' < "${ROOT}/VERSION.txt")"

if [[ ! "${VERSION}" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "invalid version in VERSION.txt: '${VERSION}' (expected X.Y.Z)" >&2
    exit 1
fi

echo "${VERSION}"
