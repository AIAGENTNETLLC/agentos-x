#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

cargo test --manifest-path "$SCRIPT_DIR/Cargo.toml" -p product-agentx packager::tests::test_local_release_package_gate_produces_verifiable_manifest -- --nocapture
