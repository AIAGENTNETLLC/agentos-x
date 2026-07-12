#!/usr/bin/env bash
# 打包 first-party AGPK 目录为 tarball（可选登记到 share 公网源）
# 注意：share 只登记元数据；tarball 需放到 HTTPS 下载源（R2/CDN）后填 URI。
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${OUT_DIR:-/tmp/agpk-firstparty-dist}"
mkdir -p "$OUT"
REGISTER="${REGISTER_SHARE:-0}"
API="${AGPK_REGISTER_URL:-https://api.agentnet.ink/share/v1/agpk/sources}"

pack_one() {
  local id="$1"
  local dir="$ROOT/deploy/agpk-firstparty/$id"
  [[ -d "$dir" ]] || { echo "missing $dir"; return 1; }
  local tar="$OUT/${id}-1.0.0.tar.gz"
  tar -czf "$tar" -C "$ROOT/deploy/agpk-firstparty" "$id"
  local sha
  sha=$(shasum -a 256 "$tar" | awk '{print $1}')
  echo "$id $sha $tar" | tee -a "$OUT/MANIFEST.txt"
  if [[ "$REGISTER" == "1" ]]; then
    local uri="${DOWNLOAD_BASE:-https://downloads.aiagentnet.cloud/agpk/firstparty}/${id}-1.0.0.tar.gz"
    # 仅当已上传工件时登记；否则只写本地清单
    if [[ "${FORCE_REGISTER:-0}" == "1" ]]; then
      local name summary
      name=$(python3 -c "import json;print(json.load(open('$dir/agpk.json')).get('name','$id'))")
      summary=$(python3 -c "import json;print(json.load(open('$dir/agpk.json')).get('description','firstparty')[:200])")
      curl -fsS -X POST "$API" -H 'content-type: application/json' -d "{
        \"package_id\": \"$id\",
        \"name\": \"$name\",
        \"version\": \"1.0.0\",
        \"summary\": \"$summary\",
        \"vendor_name\": \"AIAGENTNET LLC\",
        \"download_uri\": \"$uri\",
        \"sha256\": \"$sha\"
      }" | tee "$OUT/register-$id.json" || true
    else
      echo "SKIP register $id (set FORCE_REGISTER=1 after uploading $tar to $uri)"
    fi
  fi
}

: >"$OUT/MANIFEST.txt"
for id in org.agentnet.office.suite org.agentnet.im.desktop org.agentnet.agentx.cli org.agentnet.desktop.applet-agentx; do
  pack_one "$id" || true
done
echo "OUT=$OUT"
cat "$OUT/MANIFEST.txt"
