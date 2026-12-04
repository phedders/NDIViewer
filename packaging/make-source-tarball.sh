#!/usr/bin/env bash
# Build build/ndi-viewer-<version>.tar.gz for RPM and other source builds.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$("${ROOT}/packaging/version.sh")"
NAME="ndi-viewer-${VERSION}"
OUT="${ROOT}/build"
STAGE="$(mktemp -d)"
trap 'rm -rf "${STAGE}"' EXIT

mkdir -p "${OUT}" "${STAGE}/${NAME}"

# Copy the source tree, excluding build artifacts and VCS metadata.
tar -C "${ROOT}" -cf - \
    --exclude='./target' \
    --exclude='./build' \
    --exclude='./.git' \
    --exclude='./debian/ndi-viewer' \
    --exclude='./debian/.debhelper' \
    --exclude='./debian/files' \
    --exclude='./debian/*.substvars' \
    --exclude='./debian/debhelper-build-stamp' \
    --exclude='./android/ndi-sdk' \
    --exclude='./android/build' \
    --exclude='./android/.toolchain' \
    --exclude='./android/.cache' \
    --exclude='./android/debug.keystore' \
    --exclude='*.deb' \
    --exclude='*.rpm' \
    --exclude='*.tar.gz' \
    . | tar -C "${STAGE}/${NAME}" -xf -

# Deterministic-ish archive metadata.
mtime="${SOURCE_DATE_EPOCH:-$(date -u +%s)}"
tar --sort=name --mtime="@${mtime}" --owner=0 --group=0 --numeric-owner \
    -C "${STAGE}" -czf "${OUT}/${NAME}.tar.gz" "${NAME}"

echo "${OUT}/${NAME}.tar.gz"
