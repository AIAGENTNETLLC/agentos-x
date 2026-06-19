#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

cargo check --manifest-path "$SCRIPT_DIR/Cargo.toml"
cargo test --manifest-path "$SCRIPT_DIR/Cargo.toml" -p product-agentx
cargo check --manifest-path "$SCRIPT_DIR/Cargo.toml" -p agentx-cli -p ffi-agentx-core
bash "$SCRIPT_DIR/package-dry-run-gate.sh"
AGENTX_PLATFORM_HEALTH_PATHS="/health,/api/v1/health" \
  cargo test --manifest-path "$SCRIPT_DIR/Cargo.toml" -p product-agentx delivery_loop::tests::test_local_delivery_loop_install_self_check_runtime_upgrade_rollback
