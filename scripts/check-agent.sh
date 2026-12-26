#!/usr/bin/env bash
# Run from any directory. All edits happen inside the disposable container.
set -euo pipefail
cd "$(dirname "$0")/.."
image=${1:-chatty-agent:local}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

python3 scripts/agent-context.py > "$work/context.tar"
docker build --tag "$image" - < "$work/context.tar"
docker image save --output "$work/image.tar" "$image"
python3 scripts/agent-context.py --check-image "$work/image.tar"

docker run --rm --network none -i "$image" bash -seu <<'OFFLINE'
set -o pipefail
test "$(id -un)" = agent
test -w .
test -w "$CARGO_HOME"
test ! -e target
test -z "${CARGO_TARGET_DIR:-}"
rustc --version
cargo --version

verify() {
    cargo build --workspace --frozen || return $?
    cargo test --workspace --frozen
}

TIMEFORMAT='Cold build and tests took %3R s'
time verify
cargo run --frozen --example team
cargo fmt --all --check
cargo clippy --workspace --all-targets --frozen -- -D warnings

# A new test proves that Cargo compiled the agent's edit.
cat >> crates/protocol/src/lib.rs <<'EDIT'

#[test]
fn offline_edit_compiled() {
    assert!(serde_json::from_str::<Request>(r#"{"op":"compact","channel":"dev"}"#).is_ok());
}
EDIT
TIMEFORMAT='Edited build and tests took %3R s'
time verify | tee /tmp/edited.log
grep -Fq 'test offline_edit_compiled ... ok' /tmp/edited.log
OFFLINE
