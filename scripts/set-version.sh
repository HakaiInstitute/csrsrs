#!/usr/bin/env bash
# Set the workspace version (and the matching `csrsrs` workspace dependency
# version) in Cargo.toml. Used by the release workflows: set-version.sh 1.2.3
set -euo pipefail

V="${1:?usage: set-version.sh <version>}"
export V
perl -pi -e '
  s/^version = ".*"/version = "$ENV{V}"/ if /^version = / && !$done++;
  s/^(csrsrs = \{ path = "crates\/csrsrs", version = )"[^"]*"/$1"$ENV{V}"/;
' Cargo.toml

grep -q "^version = \"$V\"" Cargo.toml
grep -q "^csrsrs = { path = \"crates/csrsrs\", version = \"$V\" }" Cargo.toml
