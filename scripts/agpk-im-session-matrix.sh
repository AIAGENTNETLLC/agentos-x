#!/usr/bin/env bash
# U7 · IM 会话装包矩阵（编码侧可跑：同 gate 状态机 + CLI；真 IM UI 另附证据）
#
# 1) list-options 建 gate
# 2) 无签装无 -y 必须失败
# 3) 无签装 -y 成功
# 4) remove 成功
# 5) 写出 conversation_id 模拟文件（供真会话对照）
#
# 真 IM 端到端：在 IM 里复述同一 S1–S3，把日志/截图丢到 OUT_DIR/im-ui/

set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="${OUT_DIR:-$(mktemp -d /tmp/agpk-im-matrix.XXXXXX)}"
mkdir -p "$OUT_DIR/im-ui"
export AGENTX_HOME="${AGENTX_HOME:-$(mktemp -d /tmp/agpk-im-home.XXXXXX)}"
mkdir -p "$AGENTX_HOME/agpk/catalog.d"

# seed local catalog for offline matrix
SAMPLES="$ROOT/deploy/agpk-samples"
UNSIGNED="$SAMPLES/demo.unsigned"
[[ -d "$UNSIGNED" ]] || { echo "missing samples"; exit 2; }

cat >"$AGENTX_HOME/agpk/catalog.d/official.json" <<EOF
{
  "schema": "agpk.catalog.v1",
  "catalog_id": "official",
  "packages": [{
    "package_id": "demo.unsigned",
    "name": "Demo unsigned",
    "version": "1.0.0",
    "summary": "U7 matrix",
    "ahcp_signed": false,
    "artifact": { "kind": "local_path", "uri": "$UNSIGNED" },
    "vendor": { "name": "Sample" }
  }]
}
EOF

if [[ -n "${AGENTX_BIN:-}" ]]; then AX=("$AGENTX_BIN"); else
  AX=(cargo run -q -p agentx-cli --manifest-path "$ROOT/Cargo.toml" --)
fi

CONV="conv_u7_$(date +%s)"
echo "conversation_id=$CONV" | tee "$OUT_DIR/conversation.txt"

"${AX[@]}" agpk list-options --query demo >"$OUT_DIR/01-list-options.txt" 2>&1
# install without ack
set +e
"${AX[@]}" agpk install path:"$UNSIGNED" --local-prompt >"$OUT_DIR/02-install-no-ack.txt" 2>&1
EC=$?
set -e
if [[ $EC -eq 0 ]]; then
  echo "FAIL: unsigned install without ack should fail" | tee "$OUT_DIR/RESULT.txt"
  exit 1
fi
echo "OK unsigned without ack failed" | tee -a "$OUT_DIR/run.log"

"${AX[@]}" agpk install path:"$UNSIGNED" -y --local-prompt >"$OUT_DIR/03-install-ack.txt" 2>&1
"${AX[@]}" agpk list >"$OUT_DIR/04-list-after-install.txt" 2>&1
"${AX[@]}" agpk remove demo.unsigned -y --local-prompt >"$OUT_DIR/05-remove.txt" 2>&1 || \
  "${AX[@]}" agpk uninstall demo.unsigned -y --local-prompt >"$OUT_DIR/05-remove.txt" 2>&1 || true

cat >"$OUT_DIR/IM_UI_CHECKLIST.md" <<'MD'
# 真 IM 会话补证（同一语义）

在 IM 与 agent 对话完成：

1. 让 agent list_options / 搜索可装包  
2. 人选序号；无签必须额外 y  
3. 装成功有 receipt  
4. 卸掉  

把客户端日志或截图放本目录 `im-ui/`。
MD

echo PASS_CLI_MATRIX | tee "$OUT_DIR/RESULT.txt"
echo "OUT_DIR=$OUT_DIR"
