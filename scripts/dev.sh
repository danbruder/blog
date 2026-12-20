#!/usr/bin/env bash
# Dev loop like jumpy's, no extra tools: rebuild the frontend when Elm, JS,
# CSS or templates change (no Rust rebuild: debug builds read dist/ and
# static/ from disk per request), rebuild + restart the server when Rust
# or templates change (askama templates are compiled into the binary).
set -euo pipefail
cd "$(dirname "$0")/.."
export PORT="${PORT:-4000}" DATABASE_PATH="${DATABASE_PATH:-data/app.db}" RUST_LOG="${RUST_LOG:-info,blog=debug}"
export ADMIN_PASSWORD="${ADMIN_PASSWORD:-admin}" SECRET_KEY_BASE="${SECRET_KEY_BASE:-dev-secret-dev-secret-dev-secret-dev-secret}"
export MCP_API_TOKEN="${MCP_API_TOKEN:-dev-mcp-token}" PHX_HOST="${PHX_HOST:-localhost:4000}" SITE_SCHEME="${SITE_SCHEME:-http}"

frontend() { scripts/build-frontend.sh 2>&1 || true; }
server_pid=""
restart() {
  [[ -n "$server_pid" ]] && kill "$server_pid" 2>/dev/null && wait "$server_pid" 2>/dev/null || true
  if cargo build -q; then ./target/debug/blog & server_pid=$!; fi
}
trap '[[ -n "$server_pid" ]] && kill "$server_pid" 2>/dev/null; exit 0' INT TERM

stamp_fe=$(mktemp); stamp_rs=$(mktemp)
frontend; restart
echo "blog dev server on http://localhost:$PORT (admin password: $ADMIN_PASSWORD; Ctrl-C to stop)"
while sleep 0.4; do
  if [[ -n "$(find frontend/src frontend/elm.json assets/js assets/css assets/tailwind.config.js templates -newer "$stamp_fe" -print -quit)" ]]; then
    touch "$stamp_fe"; frontend; echo "[dev] frontend rebuilt"
  fi
  if [[ -n "$(find src templates Cargo.toml build.rs -newer "$stamp_rs" -print -quit)" ]]; then
    touch "$stamp_rs"; restart; echo "[dev] server restarted"
  fi
done
