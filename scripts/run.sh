#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
BIN="$PROJECT_DIR/bin/llm-usage-server"

if [ ! -x "$BIN" ]; then
  "$SCRIPT_DIR/build.sh"
fi

cd "$PROJECT_DIR"
exec "$BIN" "$@"
