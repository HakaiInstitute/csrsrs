#!/usr/bin/env bash
# Build a minimal shared libtiff for the macOS wheel: build-libtiff-macos.sh <prefix>
#
# Homebrew's libtiff targets the build machine's macOS, and delocate raises the
# wheel's platform tag to match (macOS 26 on current runners). This builds libtiff
# for MACOSX_DEPLOYMENT_TARGET (default 11.0) with zlib (system) as its only codec
# dependency; deflate and LZW cover the NRCan GeoTIFF grids.
set -euo pipefail

PREFIX="${1:?usage: build-libtiff-macos.sh <install-prefix>}"
VERSION=4.7.2
SHA256=672bd7d10aee4606171afb864f3570b83340f6a33e2c186dc0512f7145ffdf6a
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-11.0}"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
curl -fsSL -o "$work/tiff.tar.gz" "https://download.osgeo.org/libtiff/tiff-$VERSION.tar.gz"
echo "$SHA256  $work/tiff.tar.gz" | shasum -a 256 -c -
tar -xzf "$work/tiff.tar.gz" -C "$work"

cmake -S "$work/tiff-$VERSION" -B "$work/build" \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_INSTALL_PREFIX="$PREFIX" \
  -DCMAKE_INSTALL_NAME_DIR="$PREFIX/lib" \
  -DCMAKE_OSX_DEPLOYMENT_TARGET="$MACOSX_DEPLOYMENT_TARGET" \
  -DBUILD_SHARED_LIBS=ON \
  -Dtiff-tools=OFF -Dtiff-tests=OFF -Dtiff-contrib=OFF -Dtiff-docs=OFF \
  -Djpeg=OFF -Dold-jpeg=OFF -Djbig=OFF -Dlerc=OFF -Dlzma=OFF -Dzstd=OFF \
  -Dwebp=OFF -Dlibdeflate=OFF -Dzlib=ON
cmake --build "$work/build" --parallel
cmake --install "$work/build"
