#!/usr/bin/env bash
# Build the x86_64 fnOS FPK from source. Only the FPK, its SHA-256 and audit
# report are produced; no release or package registry is contacted.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

TARGET="${TARGET:-x86_64-unknown-linux-musl}"
VERSION="$(sed -n 's/^version=//p' fn-app-scheduler/manifest | head -n 1 | tr -d '\r')"
CARGO_VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
if [ -z "$VERSION" ] || [ "$VERSION" != "$CARGO_VERSION" ]; then
    echo "manifest version ($VERSION) does not match Cargo.toml version ($CARGO_VERSION)" >&2
    exit 1
fi

FNPACK_BIN="${FNPACK_BIN:-fnpack}"
if [ ! -x "$FNPACK_BIN" ] && ! command -v "$FNPACK_BIN" >/dev/null 2>&1; then
    echo "fnpack 1.2.3 is required; set FNPACK_BIN or place fnpack on PATH" >&2
    exit 1
fi
if ! command -v cargo >/dev/null 2>&1; then
    export PATH="$HOME/.cargo/bin:$PATH"
fi
if [ -z "${CC_x86_64_unknown_linux_musl:-}" ] && [ "$(uname -s)" = "Linux" ] && [ "$(uname -m)" = "x86_64" ]; then
    if command -v musl-gcc >/dev/null 2>&1; then
        export CC_x86_64_unknown_linux_musl="$(command -v musl-gcc)"
    fi
fi

cargo build --release --locked --target "$TARGET"
BIN="target/$TARGET/release/scheduler-server"
[ -f "$BIN" ] || { echo "missing release binary: $BIN" >&2; exit 1; }
install -Dm0755 "$BIN" fn-app-scheduler/app/bin/scheduler-server

# fnOS authorization and authorized app/Docker calls go through the pinned
# fnos-cli binary shipped next to scheduler-server.
FNOS_CLI="fn-app-scheduler/app/vendor/fnos-cli/linux-x64"
if [ ! -x "$FNOS_CLI" ]; then
    python3 scripts/prepare-fnos-cli.py --app-directory fn-app-scheduler/app
fi
[ -x "$FNOS_CLI" ] || { echo "missing fnos-cli runtime: $FNOS_CLI" >&2; exit 1; }

rm -f -- fn-app-scheduler.fpk
"$FNPACK_BIN" build --directory fn-app-scheduler
[ -f fn-app-scheduler.fpk ] || { echo "fnpack did not produce fn-app-scheduler.fpk" >&2; exit 1; }

mkdir -p dist
OUT="dist/fn-app-scheduler-$VERSION.fpk"
install -m0644 fn-app-scheduler.fpk "$OUT"
rm -f -- fn-app-scheduler.fpk
(
    cd dist
    sha256sum "fn-app-scheduler-$VERSION.fpk" > "fn-app-scheduler-$VERSION.fpk.sha256"
)
python3 scripts/verify-fpk.py "$OUT" --version "$VERSION" --audit dist/fpk-audit.json
echo "FPK ready: $OUT"
