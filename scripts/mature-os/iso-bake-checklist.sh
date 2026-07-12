#!/usr/bin/env bash
# U8 · 烤盘门禁清单（编码齐；执行烤盘须 kent 授权）
# 检查 bake 钩子与脚本存在，不实际烤盘。

set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="${1:-/tmp/u8-bake-checklist.txt}"

{
  echo "# U8 bake checklist $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "ROOT=$ROOT"
  echo
  for f in \
    deploy/desktop-image/build-desktop-iso.sh \
    scripts/agpk-lifecycle-smoke.sh \
    scripts/mature-os/cold-boot-evidence.sh \
    deploy/agpk-catalog \
    deploy/agpk-samples \
    deploy/preinstall-catalog.json
  do
    if [[ -e "$ROOT/$f" ]]; then
      echo "OK  $f"
    else
      echo "MISS $f"
    fi
  done
  echo
  echo "AUTH_GATE: do not run full ISO bake until kent authorizes"
  echo "POST_BAKE: cold-boot-evidence.sh --out delivery/evidence/.../m1-coldboot"
} | tee "$OUT"
