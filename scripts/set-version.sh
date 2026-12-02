#!/usr/bin/env bash
# Set the workspace version (and the matching `csrsrs` workspace dependency
# version) in Cargo.toml. Used by the release workflows: set-version.sh 1.2.3
#
# Accepted versions (git tag = "v" + version):
#   X.Y.Z            release
#   X.Y.Z-alpha.N    prerelease  (PyPI: X.Y.ZaN)
#   X.Y.Z-beta.N     prerelease  (PyPI: X.Y.ZbN)
#   X.Y.Z-rc.N       prerelease  (PyPI: X.Y.ZrcN)
# These are semver for crates.io; maturin converts them to PEP 440 for PyPI.
# pip and cargo skip prereleases unless asked for them explicitly.
#
# set-version.sh --check <version> only validates the version and changes nothing.
set -euo pipefail

CHECK=
[[ "${1:-}" == --check ]] && { CHECK=1; shift; }
V="${1:?usage: set-version.sh [--check] <version>}"
if ! [[ "$V" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-(alpha|beta|rc)\.(0|[1-9][0-9]*))?$ ]]; then
  echo "error: '$V' is not X.Y.Z or X.Y.Z-{alpha,beta,rc}.N" >&2
  exit 1
fi
[[ -n "$CHECK" ]] && exit 0
export V
perl -pi -e '
  s/^version = ".*"/version = "$ENV{V}"/ if /^version = / && !$done++;
  s/^(csrsrs = \{ path = "crates\/csrsrs", version = )"[^"]*"/$1"$ENV{V}"/;
' Cargo.toml

grep -q "^version = \"$V\"" Cargo.toml
grep -q "^csrsrs = { path = \"crates/csrsrs\", version = \"$V\" }" Cargo.toml
