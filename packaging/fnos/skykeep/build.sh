#!/usr/bin/env bash
# Build the fnOS test package. Run inside the persistent dev container:
#
#   docker exec -w /work skykeep-fnos-dev packaging/fnos/skykeep/build.sh
#
# SKYKEEP_FNOS_PROFILE=release builds the release binary instead of debug. The
# test package is unsigned (fnpack --nosign) and is for local installation only.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
PKG="${ROOT}/packaging/fnos/skykeep"
FRONTEND="${ROOT}/packaging/fnos/frontend"
PROFILE="${SKYKEEP_FNOS_PROFILE:-debug}"
TARGET="${CARGO_TARGET_DIR:-${ROOT}/target}"

if [ "$PROFILE" = "release" ]; then
  cargo build -p quince-fnos --release
  BIN="${TARGET}/release/skykeep-fnos"
else
  cargo build -p quince-fnos
  BIN="${TARGET}/debug/skykeep-fnos"
fi

if [ ! -d "${FRONTEND}/node_modules" ]; then
  npm --prefix "$FRONTEND" ci
fi
npm --prefix "$FRONTEND" run build

rm -rf "${PKG}/app/ui/www"
mkdir -p "${PKG}/app/ui/www"
cp -a "${FRONTEND}/dist/." "${PKG}/app/ui/www/"
install -m 755 "$BIN" "${PKG}/app/skykeep-fnos"

(
  cd "$PKG"
  fnpack build --nosign
)

echo "${PKG}/skykeep.fpk"
