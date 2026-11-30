#!/bin/bash
# Brand tsrs_checker with the checker's allocation lifetime 'c, on a clean checkout, from the repository root.
# Usage: tools/codemod/brand-checker.sh [report.json]
# Then `cargo check -p tsrs_checker` lists what is left for hand edits (notes/safety-brand-checker.md).
set -euo pipefail
node tools/codemod/brand-checker.mjs crates/tsrs_checker/src "${1:-${TMPDIR:-/tmp}/brand-report.json}"
node tools/codemod/brand-checker-hand.mjs crates/tsrs_checker/src
cargo fmt -p tsrs_checker
