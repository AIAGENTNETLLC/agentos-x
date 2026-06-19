#!/bin/bash
# AgentOS X · 预装件 A-2 · Forgejo 首启准备（批次2·marker 守卫·一次性）
#
# 由 agentx-forgejo-init.service 在首次启动调用（Before=agentx-forgejo.service）：
#   1. 建 Forgejo 数据/仓库目录 + 归属 agentx-svc。
#   2. 现场生成每台机唯一的 SECRET_KEY / INTERNAL_TOKEN / JWT_SECRET，覆写 app.ini 的占位串
#      （绝不出厂硬编码密钥）。
#   3. 落 marker，后续跳过。
# 🔴 不预建任何账号 / 不导任何仓库（空仓出厂）。
set -euo pipefail

INI=/etc/agentx/forgejo/app.ini
DATA=/var/lib/agentx/forgejo
FORGEJO=/opt/agentx/localsvc/bin/forgejo
MARKER="$DATA/.firstboot-done"

mkdir -p "$DATA/data/repositories" "$DATA/log"
chown -R agentx-svc:agentx-svc "$DATA"

if [ -f "$MARKER" ]; then
  echo "[forgejo-firstboot] 已完成（$MARKER 存在），跳过。"
  exit 0
fi

gen() {  # forgejo generate secret <NAME>；失败回退 openssl
  su -s /bin/bash agentx-svc -c "$FORGEJO generate secret $1" 2>/dev/null \
    || openssl rand -hex 32
}

SECRET_KEY="$(gen SECRET_KEY)"
INTERNAL_TOKEN="$(gen INTERNAL_TOKEN)"
JWT_SECRET="$(gen JWT_SECRET)"

# 覆写占位（仅替换 REPLACE_AT_FIRSTBOOT 行·不动其余配置）。
sed -i "s|^SECRET_KEY = REPLACE_AT_FIRSTBOOT|SECRET_KEY = ${SECRET_KEY}|" "$INI"
sed -i "s|^INTERNAL_TOKEN = REPLACE_AT_FIRSTBOOT|INTERNAL_TOKEN = ${INTERNAL_TOKEN}|" "$INI"
sed -i "s|^JWT_SECRET = REPLACE_AT_FIRSTBOOT|JWT_SECRET = ${JWT_SECRET}|" "$INI"
chown agentx-svc:agentx-svc "$INI"
chmod 640 "$INI"

# Forgejo 首启 migrate（建空表·幂等·DB 已由 localsvc-pg-init 建空库）。
su -s /bin/bash agentx-svc -c \
  "GITEA_WORK_DIR=$DATA HOME=$DATA $FORGEJO migrate --config $INI" || true

touch "$MARKER"
chown agentx-svc:agentx-svc "$MARKER"
echo "[forgejo-firstboot] 完成（密钥已现场生成·空仓出厂）。"
