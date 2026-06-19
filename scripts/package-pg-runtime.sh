#!/usr/bin/env bash
# package-pg-runtime.sh — 把目标平台的 PostgreSQL + pgvector 扩展打进
# agentx release tar 的 runtime/pg/ 目录。
#
# 使用方法（在宇 example-server-01 或同平台 Linux 构建机上运行）：
#
#   bash scripts/package-pg-runtime.sh [OUTPUT_DIR]
#
#   OUTPUT_DIR  — 打包输出根目录，默认 ./release-staging/runtime/pg
#
# 输出结构（与 agentx home 期望一致）：
#
#   <OUTPUT_DIR>/
#   └── runtime/
#       └── pg/
#           ├── bin/
#           │   ├── initdb
#           │   ├── postgres
#           │   └── pg_ctl
#           ├── lib/
#           │   └── postgresql/
#           │       └── vector.so          ← pgvector 扩展 .so
#           └── share/
#               └── postgresql/
#                   └── extension/
#                       ├── vector.control
#                       └── vector--*.sql
#
# PG 版本策略：优先使用系统已安装的 pg 16/17；pgvector 版本 ≥ 0.7.0。
# 脚本幂等：重复运行只会覆盖同路径文件，不会累积旧版本。
#
# 依赖：postgresql-16（或 17）、postgresql-16-pgvector（或同版本）已通过
#       apt/yum 安装在构建机上。macOS 上可用 Homebrew 安装 postgresql@16 + pgvector。
#
# 安全说明：二进制直接从系统包管理器安装的路径复制，不从网络下载，
#            不执行 curl | bash 等不可信来源。

set -euo pipefail

# ─── 配置 ────────────────────────────────────────────────────────────────────

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

OUTPUT_DIR="${1:-${REPO_ROOT}/release-staging}"
PG_RUNTIME_DIR="${OUTPUT_DIR}/runtime/pg"

# 支持的 PG 主版本，按优先级排序（高版本优先）
PG_VERSIONS=(17 16 15 14)

# ─── 工具函数 ─────────────────────────────────────────────────────────────────

log() { echo "[package-pg-runtime] $*"; }
err() { echo "[package-pg-runtime] ERROR: $*" >&2; exit 1; }

# ─── 查找已安装的 PG ──────────────────────────────────────────────────────────

find_pg_bin_dir() {
    local pg_ver=""
    local bin_dir=""

    for ver in "${PG_VERSIONS[@]}"; do
        # Linux（apt/Debian/Ubuntu）：/usr/lib/postgresql/<ver>/bin/
        if [[ -x "/usr/lib/postgresql/${ver}/bin/postgres" ]]; then
            pg_ver="${ver}"
            bin_dir="/usr/lib/postgresql/${ver}/bin"
            break
        fi
        # macOS（Homebrew）：/opt/homebrew/opt/postgresql@<ver>/bin/
        if [[ -x "/opt/homebrew/opt/postgresql@${ver}/bin/postgres" ]]; then
            pg_ver="${ver}"
            bin_dir="/opt/homebrew/opt/postgresql@${ver}/bin"
            break
        fi
        # 通用：pg_config 查询
        local pg_config_path
        if pg_config_path="$(command -v "pg_config_${ver}" 2>/dev/null || \
                             command -v "pg_config${ver}" 2>/dev/null)"; then
            local candidate
            candidate="$(${pg_config_path} --bindir 2>/dev/null || true)"
            if [[ -x "${candidate}/postgres" ]]; then
                pg_ver="${ver}"
                bin_dir="${candidate}"
                break
            fi
        fi
    done

    if [[ -z "${pg_ver}" ]]; then
        # 最后尝试系统 PATH 中的 postgres
        if command -v postgres &>/dev/null; then
            bin_dir="$(dirname "$(command -v postgres)")"
            pg_ver="$(postgres --version 2>/dev/null | grep -oP '\d+' | head -1)"
            log "Found postgres in PATH: ${bin_dir} (version ~${pg_ver})"
        else
            err "No PostgreSQL installation found. Install postgresql-16 (or 15/17) first.
  Ubuntu/Debian: sudo apt-get install -y postgresql-16 postgresql-16-pgvector
  macOS:         brew install postgresql@16 pgvector"
        fi
    else
        log "Found PostgreSQL ${pg_ver} at ${bin_dir}"
    fi

    # 输出给调用方
    echo "${bin_dir}:${pg_ver}"
}

find_pg_lib_dir() {
    local pg_ver="$1"
    local candidates=(
        "/usr/lib/postgresql/${pg_ver}/lib"           # Debian/Ubuntu
        "/usr/pgsql-${pg_ver}/lib"                    # RHEL/CentOS
        "/opt/homebrew/opt/postgresql@${pg_ver}/lib/postgresql"  # macOS Homebrew
        "/usr/local/lib/postgresql"
    )
    for d in "${candidates[@]}"; do
        if [[ -d "${d}" ]]; then
            echo "${d}"
            return 0
        fi
    done
    # pg_config fallback
    if command -v "pg_config_${pg_ver}" &>/dev/null; then
        "pg_config_${pg_ver}" --pkglibdir 2>/dev/null && return 0
    fi
    if command -v pg_config &>/dev/null; then
        pg_config --pkglibdir 2>/dev/null && return 0
    fi
    err "Cannot find PostgreSQL lib dir for version ${pg_ver}"
}

find_pg_share_dir() {
    local pg_ver="$1"
    local candidates=(
        "/usr/share/postgresql/${pg_ver}"             # Debian/Ubuntu
        "/usr/pgsql-${pg_ver}/share"                  # RHEL/CentOS
        "/opt/homebrew/opt/postgresql@${pg_ver}/share/postgresql@${pg_ver}"  # macOS Homebrew
        "/usr/local/share/postgresql"
    )
    for d in "${candidates[@]}"; do
        if [[ -d "${d}" ]]; then
            echo "${d}"
            return 0
        fi
    done
    if command -v pg_config &>/dev/null; then
        pg_config --sharedir 2>/dev/null && return 0
    fi
    err "Cannot find PostgreSQL share dir for version ${pg_ver}"
}

# ─── 主流程 ───────────────────────────────────────────────────────────────────

main() {
    log "Output root: ${PG_RUNTIME_DIR}"
    log "Detecting PostgreSQL installation..."

    # 解析 bin_dir 和 pg_ver
    local result
    result="$(find_pg_bin_dir)"
    local bin_dir="${result%%:*}"
    local pg_ver="${result##*:}"

    # 验证必需二进制存在
    for bin in initdb postgres pg_ctl; do
        [[ -x "${bin_dir}/${bin}" ]] || \
            err "Required binary not found: ${bin_dir}/${bin}"
    done

    local lib_dir
    lib_dir="$(find_pg_lib_dir "${pg_ver}")"
    local share_dir
    share_dir="$(find_pg_share_dir "${pg_ver}")"

    log "pg bin:   ${bin_dir}"
    log "pg lib:   ${lib_dir}"
    log "pg share: ${share_dir}"

    # ── 创建输出目录结构（幂等）──────────────────────────────────────────────
    mkdir -p \
        "${PG_RUNTIME_DIR}/bin" \
        "${PG_RUNTIME_DIR}/lib/postgresql" \
        "${PG_RUNTIME_DIR}/share/postgresql/extension"

    # ── 复制核心二进制 ────────────────────────────────────────────────────────
    log "Copying pg binaries..."
    for bin in initdb postgres pg_ctl; do
        cp -f "${bin_dir}/${bin}" "${PG_RUNTIME_DIR}/bin/${bin}"
        chmod 755 "${PG_RUNTIME_DIR}/bin/${bin}"
    done

    # ── 复制 pgvector 扩展 ────────────────────────────────────────────────────
    #
    # pgvector 安装路径因发行版不同：
    #   Debian/Ubuntu: /usr/lib/postgresql/<ver>/lib/vector.so
    #                  /usr/share/postgresql/<ver>/extension/vector*
    #   RHEL:          /usr/pgsql-<ver>/lib/vector.so
    #   macOS Homebrew: brew install pgvector 后路径同 lib_dir

    log "Copying pgvector extension..."

    # 查找 vector.so
    local vector_so=""
    local so_candidates=(
        "${lib_dir}/vector.so"
        "${lib_dir}/postgresql/vector.so"
        "/usr/lib/postgresql/${pg_ver}/lib/vector.so"
        "/usr/pgsql-${pg_ver}/lib/vector.so"
    )
    for f in "${so_candidates[@]}"; do
        if [[ -f "${f}" ]]; then
            vector_so="${f}"
            break
        fi
    done

    if [[ -z "${vector_so}" ]]; then
        log "WARNING: vector.so not found. Install pgvector:"
        log "  Ubuntu/Debian: sudo apt-get install -y postgresql-${pg_ver}-pgvector"
        log "  macOS:         brew install pgvector"
        log "  Build from source: https://github.com/pgvector/pgvector"
        log "Continuing without pgvector — embedded PG will start but ensure_schema will fail."
    else
        log "Found vector.so: ${vector_so}"
        cp -f "${vector_so}" "${PG_RUNTIME_DIR}/lib/postgresql/vector.so"
    fi

    # 查找 vector extension control + SQL 文件
    local vector_control=""
    local ext_candidates=(
        "${share_dir}/extension"
        "/usr/share/postgresql/${pg_ver}/extension"
        "/usr/pgsql-${pg_ver}/share/extension"
        "/opt/homebrew/share/postgresql@${pg_ver}/extension"
    )
    for ext_dir in "${ext_candidates[@]}"; do
        if [[ -f "${ext_dir}/vector.control" ]]; then
            vector_control="${ext_dir}/vector.control"
            log "Found vector extension files: ${ext_dir}"
            cp -f "${ext_dir}"/vector.control "${PG_RUNTIME_DIR}/share/postgresql/extension/"
            # 复制所有 vector--*.sql 文件
            for f in "${ext_dir}"/vector--*.sql; do
                [[ -f "${f}" ]] && cp -f "${f}" "${PG_RUNTIME_DIR}/share/postgresql/extension/"
            done
            break
        fi
    done

    if [[ -z "${vector_control}" ]]; then
        log "WARNING: vector.control not found — pgvector extension files may not be installed."
    fi

    # ── 写入版本元数据文件 ────────────────────────────────────────────────────
    local pg_full_version
    pg_full_version="$("${bin_dir}/postgres" --version 2>/dev/null || echo "unknown")"
    cat > "${PG_RUNTIME_DIR}/VERSION.txt" <<EOF
# agentx embedded PG runtime metadata
# Generated by scripts/package-pg-runtime.sh
pg_version=${pg_ver}
pg_full_version=${pg_full_version}
packaged_at=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
source=system-package-manager
EOF

    # ── 验证输出 ──────────────────────────────────────────────────────────────
    log "Verification:"
    for bin in initdb postgres pg_ctl; do
        if [[ -x "${PG_RUNTIME_DIR}/bin/${bin}" ]]; then
            log "  OK  bin/${bin}"
        else
            err "  MISSING bin/${bin}"
        fi
    done
    [[ -f "${PG_RUNTIME_DIR}/lib/postgresql/vector.so" ]] && \
        log "  OK  lib/postgresql/vector.so" || \
        log "  WARN lib/postgresql/vector.so (missing — pgvector not installed?)"
    [[ -f "${PG_RUNTIME_DIR}/share/postgresql/extension/vector.control" ]] && \
        log "  OK  share/postgresql/extension/vector.control" || \
        log "  WARN share/.../vector.control (missing)"

    log ""
    log "Done. Package at: ${PG_RUNTIME_DIR}"
    log "Include in release tarball as: runtime/pg/ → agentx_home/runtime/pg/"
}

main "$@"
