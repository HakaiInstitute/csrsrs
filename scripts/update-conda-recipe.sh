#!/usr/bin/env bash
# Point the conda-forge recipe at a pushed release tag: sets `tag` and the source tarball's `sha256`
# in packaging/conda-forge/recipe.yaml. Run after the tag is on GitHub:
#   scripts/update-conda-recipe.sh v1.2.3
set -euo pipefail

TAG="${1:?usage: update-conda-recipe.sh <tag>}"
"$(dirname "$0")/set-version.sh" --check "${TAG#v}"
RECIPE="$(dirname "$0")/../packaging/conda-forge/recipe.yaml"
URL="https://github.com/HakaiInstitute/csrsrs/archive/refs/tags/$TAG.tar.gz"

SHA="$(curl -fsSL --retry 3 "$URL" | shasum -a 256 | cut -d' ' -f1)"
export TAG SHA
perl -pi -e '
  s/^(  tag: ).*/$1$ENV{TAG}/;
  s/^(  sha256: ).*/$1$ENV{SHA}/;
' "$RECIPE"

grep -q "^  tag: $TAG$" "$RECIPE"
grep -q "^  sha256: $SHA$" "$RECIPE"
echo "recipe: $TAG ($SHA)"
