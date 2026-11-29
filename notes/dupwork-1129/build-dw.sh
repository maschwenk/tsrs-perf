#!/usr/bin/env bash
# Build the dupwork census binary at the given sha.
set -uo pipefail
source /etc/environment 2>/dev/null || true
export PATH=$HOME/.cargo/bin:$PATH
sha=$1
git -C ~/tsrs-src fetch -q origin hill-climb/dupwork-1129
[ -d ~/srcs/dw ] || git -C ~/tsrs-src worktree add -q --detach ~/srcs/dw "$sha"
git -C ~/srcs/dw checkout -q --detach "$sha"
cd ~/srcs/dw && CARGO_TARGET_DIR=~/target-dw nice -n 10 cargo build --locked --release -p tsrs_cli -p tsrs_checker --features tsrs_checker/dupwork > ~/build-dw.log 2>&1 && cp ~/target-dw/release/tsrs ~/tsrs-dw && echo "BUILT dw $(date -u +%T)" || { echo "BUILD FAILED"; grep -E "^(error|warning)" -A6 ~/build-dw.log | head -80; }
