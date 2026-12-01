#!/usr/bin/env bash
# Download the NRCan grid files csrsrs needs from the PROJ CDN.
#
# Usage: scripts/fetch-grids.sh [DIR]
#
# DIR defaults to PROJ's per-user data directory, which PROJ always searches.
# If you use another directory, point csrsrs at it with CSRSRS_GRID_DIR (tests),
# `--grid-dir` (CLI) or `TransformerBuilder::search_path` (Rust).
set -euo pipefail

GRIDS=(
  ca_nrc_NAD83v70VG.tif
  ca_nrc_CGG2013an83.tif
  ca_nrc_CGG2013n83.tif
  ca_nrc_HT2_2010v70.tif
)
CDN="${PROJ_CDN:-https://cdn.proj.org}"

default_dir() {
  case "$(uname -s)" in
    Darwin) echo "$HOME/Library/Application Support/proj" ;;
    MINGW* | MSYS* | CYGWIN*) echo "${LOCALAPPDATA}/proj" ;;
    *) echo "${XDG_DATA_HOME:-$HOME/.local/share}/proj" ;;
  esac
}

dir="${1:-$(default_dir)}"
mkdir -p "$dir"
for g in "${GRIDS[@]}"; do
  if [[ -s "$dir/$g" ]]; then
    echo "have  $g"
  else
    echo "fetch $g"
    curl -fsSL --retry 3 -o "$dir/$g.part" "$CDN/$g"
    mv "$dir/$g.part" "$dir/$g"
  fi
done
echo "grids in: $dir"
