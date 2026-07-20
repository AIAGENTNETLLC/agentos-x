#!/usr/bin/env bash
# AgentOS X 无头服务器安装脚本
#
# 用途：在已有 Linux server（裸金属 / VPS / 容器）上安装 headless AgentOS X。
# 无 GUI 依赖；cloud-init 友好；幂等（可重复执行）。
#
# 使用方法：
#   curl -fsSL https://... | bash          # 无交互（全部从 env 读）
#   bash install-server.sh                  # 交互式（未配置项逐一询问）
#   bash install-server.sh --config setup.toml  # 从 TOML/JSON 配置文件读
#
# 环境变量（可写入 /etc/agentx/setup.env 后执行）：
#   AGENTX_LLM_BASE_URL   LLM 端点（如 https://api.openai.com/v1）
#   AGENTX_LLM_MODEL      模型 ID
#   AGENTX_LLM_KEY        API Key
#   AGENTX_IDENTITY       register | offline（默认 register）
#   AGENTX_AGIN_ENDPOINT  树根 URL（默认 https://api.agentnet.ink/identity）
#   AGENTX_TZ             IANA 时区（默认 Asia/Shanghai）
#   AGENTX_LOCALE         zh-CN | en（默认 zh-CN）
#   AGENTX_HOME           agent home 目录（默认 /opt/agentx）
#
# 需要 root（装 binary / systemd units）。

set -euo pipefail

# ── 解析参数 ──────────────────────────────────────────────────────────────────
CONFIG_FILE=""
DRY_RUN=0
while [[ $# -gt 0 ]]; do
    case "$1" in
        --config) CONFIG_FILE="$2"; shift 2 ;;
        --dry-run) DRY_RUN=1; shift ;;
        -h|--help)
            sed -n '2,40p' "$0" | grep '^#' | sed 's/^# \?//'
            exit 0
            ;;
        *) echo "未知参数: $1"; exit 1 ;;
    esac
done

# ── 常量 ──────────────────────────────────────────────────────────────────────
AGENTX_HOME="${AGENTX_HOME:-/opt/agentx}"
AGENTX_USER="agentx"
INSTALL_DIR="/usr/local/bin"
LIB_DIR="/usr/local/lib/agentx"
SYSTEMD_DIR="/etc/systemd/system"
ETC_DIR="/etc/agentx"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# ── 权限检查 ──────────────────────────────────────────────────────────────────
if [[ $EUID -ne 0 ]]; then
    echo "错误：需要 root 权限（请用 sudo 执行）" >&2
    exit 1
fi

log() { echo "[install] $*"; }
brand_banner() {
  echo
  echo "  AgentOS X Server · AgentNet"
  echo "  Enterprise AI Agent Communication OS"
  if [[ -f /usr/share/agentos-x/brand/server/line-art-512.png ]]; then
    echo "  Brand (line art): /usr/share/agentos-x/brand/server/line-art-512.png"
  elif [[ -f "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/../brand/server/line-art-512.png" ]]; then
    echo "  Brand (line art): $(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/../brand/server/line-art-512.png"
  fi
  echo
}
brand_banner

warn() { echo "[install][WARN] $*" >&2; }

# ── dry-run 模式 ──────────────────────────────────────────────────────────────
if [[ $DRY_RUN -eq 1 ]]; then
    log "dry-run 模式：打印安装步骤，不真正写入系统"
    log "  安装目录：$INSTALL_DIR"
    log "  systemd units：$SYSTEMD_DIR"
    log "  AGENTX_HOME：$AGENTX_HOME"
    log "  用户：$AGENTX_USER"
    exit 0
fi

# ── 1. 创建系统用户 ───────────────────────────────────────────────────────────
log "创建系统用户 $AGENTX_USER..."
if ! id "$AGENTX_USER" &>/dev/null; then
    useradd --system --no-create-home --shell /sbin/nologin \
        --comment "AgentOS X service account" "$AGENTX_USER"
    log "  用户 $AGENTX_USER 已创建"
else
    log "  用户 $AGENTX_USER 已存在，跳过"
fi

# ── 2. 创建目录结构 ───────────────────────────────────────────────────────────
log "创建目录..."
install -d -m 755 -o "$AGENTX_USER" -g "$AGENTX_USER" "$AGENTX_HOME"
install -d -m 755 "$ETC_DIR"
install -d -m 755 "$LIB_DIR"
# pg-init marker 目录。
install -d -m 755 -o "$AGENTX_USER" -g "$AGENTX_USER" "$AGENTX_HOME/run"
install -d -m 755 -o "$AGENTX_USER" -g "$AGENTX_USER" "$AGENTX_HOME/pg"

# ── 3. 安装 binary ────────────────────────────────────────────────────────────
log "安装 binary..."
# 优先从脚本同级目录的 bin/ 子目录找编译好的 binary；
# 没有则尝试当前目录；或由调用方提前把 binary 放到 /tmp/agentx-binaries/。
BINARY_SEARCH_DIRS=("$SCRIPT_DIR/bin" "/tmp/agentx-binaries" ".")
BINARIES=(agentx office-suite-api agentx-api)

for binary in "${BINARIES[@]}"; do
    found=0
    for dir in "${BINARY_SEARCH_DIRS[@]}"; do
        if [[ -f "$dir/$binary" ]]; then
            install -m 755 "$dir/$binary" "$INSTALL_DIR/$binary"
            log "  已安装 $binary → $INSTALL_DIR/$binary"
            found=1
            break
        fi
    done
    if [[ $found -eq 0 ]]; then
        warn "  $binary 未找到（搜索路径：${BINARY_SEARCH_DIRS[*]}），跳过"
    fi
done

# ── 4. 安装 pg-init.sh 辅助脚本 ──────────────────────────────────────────────
log "安装 pg-init.sh..."
cat > "$LIB_DIR/pg-init.sh" << 'PGINIT'
#!/usr/bin/env bash
# AgentOS X 嵌入式 PG 首启初始化（幂等·marker 守卫）
set -euo pipefail

AGENTX_HOME="${AGENTX_HOME:-/opt/agentx}"
PG_DATA="$AGENTX_HOME/pg/data"
PG_MARKER="$AGENTX_HOME/pg/.initialized"
PG_BIN="${AGENTX_HOME}/runtime/pg/bin"

# 优先用 embedded-pg bundle；回退系统 pg。
INITDB="${PG_BIN}/initdb"
CREATEDB="${PG_BIN}/createdb"
[[ -x "$INITDB" ]] || INITDB="$(command -v initdb 2>/dev/null || echo initdb)"
[[ -x "$CREATEDB" ]] || CREATEDB="$(command -v createdb 2>/dev/null || echo createdb)"

if [[ -f "$PG_MARKER" ]]; then
    echo "[pg-init] 已初始化（marker 存在），跳过"
    exit 0
fi

echo "[pg-init] initdb $PG_DATA..."
mkdir -p "$PG_DATA"
"$INITDB" -D "$PG_DATA" --encoding=UTF8 --locale=C.UTF-8 --auth=trust

# 启动临时 PG 建 DB 后立即停。
PG_SOCKET_DIR="$(dirname "$PG_DATA")/sock"
mkdir -p "$PG_SOCKET_DIR"
"${PG_BIN}/pg_ctl" start -w -t 30 -D "$PG_DATA" \
    -o "-c listen_addresses='' -c unix_socket_directories=$PG_SOCKET_DIR"

"$CREATEDB" -h "$PG_SOCKET_DIR" agentx_mem  2>/dev/null || true
"$CREATEDB" -h "$PG_SOCKET_DIR" agentx_office 2>/dev/null || true

"${PG_BIN}/pg_ctl" stop -m fast -D "$PG_DATA"

touch "$PG_MARKER"
echo "[pg-init] 完成"
PGINIT
chmod +x "$LIB_DIR/pg-init.sh"

# ── 5. 安装 systemd units ─────────────────────────────────────────────────────
log "安装 systemd units..."
UNITS_SRC="$SCRIPT_DIR/systemd"
if [[ ! -d "$UNITS_SRC" ]]; then
    warn "systemd units 目录不存在：$UNITS_SRC，跳过"
else
    for unit in "$UNITS_SRC"/*.service "$UNITS_SRC"/*.timer; do
        [[ -f "$unit" ]] || continue
        unit_name="$(basename "$unit")"
        install -m 644 "$unit" "$SYSTEMD_DIR/$unit_name"
        log "  已安装 $unit_name"
    done
fi

# ── 6. 写 /etc/agentx/agentx.env 基础环境（daemon ExecStart 前置）─────────────
log "写 /etc/agentx/agentx.env..."
cat > "$ETC_DIR/agentx.env" << EOF
AGENTX_HOME=$AGENTX_HOME
EOF
chmod 600 "$ETC_DIR/agentx.env"

# ── 7. systemd reload ─────────────────────────────────────────────────────────
log "systemctl daemon-reload..."
systemctl daemon-reload

# ── 8. SSH 产品默认（与 ISO 烤盘一致）──────────────────────────────────────
log "SSH 产品默认：agentx/agentx · root/agentx · enable ssh..."
if id agentx &>/dev/null; then
  usermod -s /bin/bash agentx 2>/dev/null || true
  echo "agentx:agentx" | chpasswd 2>/dev/null || true
fi
echo "root:agentx" | chpasswd 2>/dev/null || true
mkdir -p /etc/ssh/sshd_config.d
printf "%s\n" \
  "# AgentOS X Server · product remote access" \
  "PasswordAuthentication yes" \
  "KbdInteractiveAuthentication yes" \
  "PermitRootLogin yes" \
  "PubkeyAuthentication yes" \
  "UsePAM yes" \
  > /etc/ssh/sshd_config.d/99-agentos-x-ssh.conf
chmod 644 /etc/ssh/sshd_config.d/99-agentos-x-ssh.conf
systemctl enable ssh 2>/dev/null || systemctl enable sshd 2>/dev/null || true
systemctl restart ssh 2>/dev/null || systemctl restart sshd 2>/dev/null || true

# ── 8b. enable 但暂不 start agentx（等首配完成后再起）────────────────────────
log "enable systemd units（不 start·等首配完成）..."
systemctl enable agentx-pg-init.service  2>/dev/null || true
systemctl enable agentx-firewall.service 2>/dev/null || true
systemctl enable agentx-daemon.service   2>/dev/null || true
systemctl enable office-suite-api.service 2>/dev/null || true
systemctl enable agentx-housekeep.timer 2>/dev/null || true
systemctl enable agentx-notify-poll.timer 2>/dev/null || true

# ── 9. 首配 (agentx server-setup) ────────────────────────────────────────────
log ""
log "═══════════════════════════════════════════════════════════"
log "  Binary 和 systemd units 已安装。"
log "  接下来运行首配（写入 LLM / 身份配置）："
log ""
if [[ -n "$CONFIG_FILE" ]]; then
    log "  agentx server-setup --config $CONFIG_FILE"
    log ""
    log "  正在执行首配..."
    if [[ -x "$INSTALL_DIR/agentx" ]]; then
        sudo -u "$AGENTX_USER" AGENTX_HOME="$AGENTX_HOME" \
            "$INSTALL_DIR/agentx" server-setup --config "$CONFIG_FILE" || {
            warn "首配执行失败（见上方错误），请手动运行 agentx server-setup"
        }
    else
        warn "agentx binary 未找到，请手动运行："
        warn "  agentx server-setup --config $CONFIG_FILE"
    fi
else
    log "  # 方式 A：env 变量配置后运行"
    log "  export AGENTX_LLM_BASE_URL=https://api.openai.com/v1"
    log "  export AGENTX_LLM_MODEL=gpt-4o"
    log "  export AGENTX_LLM_KEY=sk-..."
    log "  agentx server-setup"
    log ""
    log "  # 方式 B：从 TOML 配置文件"
    log "  agentx server-setup --config /etc/agentx/setup.toml"
    log ""
    log "  # cloud-init：把 env 写入 /etc/agentx/setup.env 后："
    log "  set -a && source /etc/agentx/setup.env && set +a"
    log "  agentx server-setup"
fi
log ""
log "  首配完成后启动服务："
log "  systemctl start agentx-daemon.service"
log "═══════════════════════════════════════════════════════════"
