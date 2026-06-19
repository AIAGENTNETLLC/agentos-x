#!/bin/bash
# AgentOS X · 预装本地服务 PG 首启初始化（批次2·A-1 Forge V2 / A-2 Forgejo 后端）
#
# 由 agentx-localsvc-pg-init.service 在 installed 系统**首次启动**调用（marker 守卫·只跑一次）：
#   1. initdb 全新空 data dir（--locale=C·--auth=trust·复用 embedded-pg bundle 的 initdb）
#   2. 临时起 PG，建：
#        - role  forge   / db forgeforge   → Forge V2 API（首启自跑 9 migration 建空表）
#        - role  forgejo / db forgejo      → Forgejo（首启初始化空仓库存储）
#   3. 停临时 PG，落 marker。
#
# 🔴 出厂空库铁律：本脚本只 initdb + CREATE DATABASE 空库 + CREATE ROLE，**绝不导入任何
#    AgentNet 自有 Forge 任务数据 / 代码仓**（预装清单 §0：只烤空软件·不烤资产）。
#    Forge 表结构由 forge-api 首启 include_str! migration 自建；Forgejo 仓库由其首启初始化。
set -euo pipefail

PG_BIN=/opt/agentx/runtime/pg/bin
PGROOT=/var/lib/agentx/localsvc-pg
PGDATA="$PGROOT/data"
SOCKDIR="$PGROOT"
MARKER="$PGROOT/.initialized"
PGPORT=15432

# Forge / Forgejo DB 凭据（本机回环·trust 鉴权·密码仅占位满足连接串格式）。
FORGE_DB=forgeforge
FORGE_ROLE=forge
FORGE_PASS=forge_local
FORGEJO_DB=forgejo
FORGEJO_ROLE=forgejo
FORGEJO_PASS=forgejo_local

if [ -f "$MARKER" ]; then
  echo "[localsvc-pg-init] 已初始化（$MARKER 存在），跳过。"
  exit 0
fi

echo "[localsvc-pg-init] 首启初始化本地服务 PG → $PGDATA"
mkdir -p "$PGROOT"
chown -R agentx-svc:agentx-svc "$PGROOT"

# 1. initdb 空库（以 agentx-svc 身份·--locale=C 避 locale 依赖·trust 鉴权回环够用）
if [ ! -s "$PGDATA/PG_VERSION" ]; then
  su -s /bin/bash agentx-svc -c \
    "$PG_BIN/initdb -D '$PGDATA' --locale=C --encoding=UTF8 --auth=trust -U postgres"
fi

# 2. 临时起 PG（仅 unix socket·不开 TCP·建库期不对外）
su -s /bin/bash agentx-svc -c \
  "$PG_BIN/pg_ctl start -w -t 30 -D '$PGDATA' -o \"-c listen_addresses='' -c unix_socket_directories='$SOCKDIR'\""

PSQL="$PG_BIN/psql -h $SOCKDIR -U postgres -d postgres -v ON_ERROR_STOP=1"

create_role_db() {  # create_role_db <role> <pass> <db>
  local role="$1" pass="$2" db="$3"
  # 幂等：role/db 不存在才建（CREATE ROLE/DATABASE 无 IF NOT EXISTS·先查 catalog）。
  su -s /bin/bash agentx-svc -c \
    "$PSQL -tAc \"SELECT 1 FROM pg_roles WHERE rolname='$role'\" | grep -q 1 || \
     $PSQL -c \"CREATE ROLE $role LOGIN PASSWORD '$pass'\""
  su -s /bin/bash agentx-svc -c \
    "$PSQL -tAc \"SELECT 1 FROM pg_database WHERE datname='$db'\" | grep -q 1 || \
     $PSQL -c \"CREATE DATABASE $db OWNER $role\""
}

echo "[localsvc-pg-init] 建空库 Forge V2: role=$FORGE_ROLE db=$FORGE_DB"
create_role_db "$FORGE_ROLE" "$FORGE_PASS" "$FORGE_DB"
echo "[localsvc-pg-init] 建空库 Forgejo: role=$FORGEJO_ROLE db=$FORGEJO_DB"
create_role_db "$FORGEJO_ROLE" "$FORGEJO_PASS" "$FORGEJO_DB"

# 3. 停临时 PG + 落 marker
su -s /bin/bash agentx-svc -c "$PG_BIN/pg_ctl stop -m fast -D '$PGDATA'"
touch "$MARKER"
chown agentx-svc:agentx-svc "$MARKER"
echo "[localsvc-pg-init] 完成（空库·无业务数据）。"
