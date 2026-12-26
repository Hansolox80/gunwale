#!/usr/bin/env bash
# A tag must name the version of Cargo.toml. The program compares versions to find updates: one that
# is published under a newer name would offer itself as an update without end.
#
# Usage: packaging/check_tag.sh TAG

set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
VERSION="$(sed -nE 's/^version = "([^"]+)".*/\1/p' Cargo.toml | head -n 1)"
if [[ -z "${VERSION}" || "${1:-}" != "v${VERSION}" ]]; then
  echo "::error::The tag is '${1:-}', but Cargo.toml has version '${VERSION}'" >&2
  exit 1
fi
echo "Tag and Cargo.toml have the same version: ${VERSION}"
