#!/usr/bin/env bash
set -euo pipefail

# Build outside Synology Drive by default so Cargo's ~500MB intermediate target/
# artifacts never bog down Synology Drive cloud sync across machines.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${TMPDIR:-/tmp}/llm-usage-server-target}"

if ! command -v cargo >/dev/null 2>&1; then
  echo "Error: cargo is not installed. Install Rust first with:" >&2
  echo "  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
  exit 1
fi

cd "$PROJECT_DIR"
echo "Building llm-usage-server (CARGO_TARGET_DIR=$CARGO_TARGET_DIR)..."
cargo build --release "$@"

mkdir -p "$PROJECT_DIR/bin"
cp "$CARGO_TARGET_DIR/release/llm-usage-server" "$PROJECT_DIR/bin/llm-usage-server"
chmod +x "$PROJECT_DIR/bin/llm-usage-server"
echo "Built binary -> $PROJECT_DIR/bin/llm-usage-server"
