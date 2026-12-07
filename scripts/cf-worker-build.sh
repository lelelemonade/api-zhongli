#!/usr/bin/env bash
# Build the Cloudflare Worker Wasm bundle via worker-build.
# Bootstraps rustup when cargo is missing (Cloudflare Workers Builds image
# has Node but no Rust — see https://developers.cloudflare.com/workers/ci-cd/builds/build-image/).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CARGO_ENV="${CARGO_HOME:-$HOME/.cargo}/env"

load_cargo_env() {
  if [[ -f "$CARGO_ENV" ]]; then
    # shellcheck disable=SC1090
    source "$CARGO_ENV"
  fi
}

ensure_rust() {
  load_cargo_env
  if command -v cargo >/dev/null 2>&1 && command -v rustup >/dev/null 2>&1; then
    rustup target add wasm32-unknown-unknown
    return 0
  fi

  echo "cargo/rustup not found; installing Rust toolchain for Workers Builds..."
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
    | sh -s -- -y --profile minimal --default-toolchain stable
  load_cargo_env
  rustup target add wasm32-unknown-unknown
}

ensure_rust

if ! command -v cargo >/dev/null 2>&1; then
  echo "error: cargo still not on PATH after rustup install" >&2
  exit 127
fi

cargo install -q "worker-build@0.9.0"

case "${1:-}" in
  --cloudflare-dir)
    # Invoked with cwd/root expected to be cloudflare/ (dashboard Root = cloudflare
    # or local `cd cloudflare && wrangler deploy`).
    cd "$ROOT/cloudflare"
    worker-build --release
    ;;
  ""|--repo-root)
    # Invoked from repo root (dashboard Root = /).
    cd "$ROOT/cloudflare"
    worker-build --release
    ;;
  *)
    echo "usage: $0 [--repo-root|--cloudflare-dir]" >&2
    exit 2
    ;;
esac
