#!/usr/bin/env bash
# AgentOS X — Legacy 迁移 export manifest（shell 池脚本）
#
# Task 18.2: 导出用户目录/PG 逻辑备份+版本/设备身份/网络代理存储策略/AGPK 列表+
# 应用数据/unsupported /etc drift，每个对象记录 hash/size/perm/恢复结果。
# 实际备份数据写入 <backup-target>/data/{home,pg,identity,network,agpk,etc-drift}/。
#
# 输出：<backup-target>/export-manifest.json（每个对象 restore_result: "pending"）
# 退出码：0 成功 / 非 0 失败
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本/分区大小
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#   - 默认 dry-run；--yes 才实际写备份数据
#
# 用法：
#   export-manifest.sh --backup-target <path> [--include-pg <bool>] [--include-agpk <bool>] [--yes]
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

agentos_assert_strict_mode

BACKUP_TARGET="${AGENTOS_BACKUP_TARGET:-/mnt/backup}"
INCLUDE_PG="true"
INCLUDE_AGPK="true"
APPLY=0  # 默认 dry-run

usage() {
    cat >&2 <<USAGE
Usage: export-manifest.sh --backup-target <path> \\
  [--include-pg <true|false>] [--include-agpk <true|false>] [--yes]

Required:
  --backup-target    writable directory for manifest and data/

Optional:
  --include-pg       include PG logical backup (default: true)
  --include-agpk     include AGPK list + app data (default: true)
  --yes              actually write backup data (default: dry-run, print plan only)
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --backup-target) BACKUP_TARGET="$2"; shift 2;;
        --include-pg)    INCLUDE_PG="$2"; shift 2;;
        --include-agpk)  INCLUDE_AGPK="$2"; shift 2;;
        --yes)           APPLY=1; shift;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "export_manifest_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

die() {
    agentos_log_error "export_manifest" "$*"
    exit "${AGENTOS_EXIT_UNKNOWN}"
}

[[ -n "${BACKUP_TARGET}" ]] || die "--backup-target required"
case "${INCLUDE_PG}" in true|false) ;; *) die "--include-pg must be true|false";; esac
case "${INCLUDE_AGPK}" in true|false) ;; *) die "--include-agpk must be true|false";; esac

mkdir -p "${BACKUP_TARGET}"

agentos_log_info "export_manifest_start" \
    "backup_target=${BACKUP_TARGET} include_pg=${INCLUDE_PG} include_agpk=${INCLUDE_AGPK} apply=${APPLY}"

DATA_DIR="${BACKUP_TARGET}/data"
for sub in home pg identity network agpk etc-drift; do
    mkdir -p "${DATA_DIR}/${sub}"
done

# ── 1. 用户目录：/home/*（排除 .cache、.local/share/Trash）──────────────────
# 每个 top-level 用户目录打包为 data/home/<user>.tar.gz，记录 hash/size/perm/owner
HOME_ITEMS_JSON="[]"
HOME_USERS=()
if [[ -d /home ]]; then
    while IFS= read -r u; do
        [[ -n "${u}" ]] && HOME_USERS+=("${u}")
    done < <(ls -1 /home 2>/dev/null || true)
fi

agentos_log_info "export_manifest_home" "users=${#HOME_USERS[@]} apply=${APPLY}"
for user in "${HOME_USERS[@]}"; do
    src="/home/${user}"
    dst="${DATA_DIR}/home/${user}.tar.gz"
    if [[ "${APPLY}" -eq 1 ]]; then
        # 排除 .cache、.local/share/Trash
        tar --exclude='.cache' --exclude='.local/share/Trash' \
            -czf "${dst}" -C /home "${user}" 2>/dev/null || {
            agentos_log_warn "export_manifest_home" "tar failed for ${user}"
            continue
        }
        sha="$(agentos_sha256 "${dst}")"
        size="$(stat -c '%s' "${dst}" 2>/dev/null || stat -f '%z' "${dst}" 2>/dev/null || echo 0)"
        perm="$(stat -c '%a' "${src}" 2>/dev/null || stat -f '%Lp' "${src}" 2>/dev/null || echo 0)"
        owner="$(stat -c '%U:%G' "${src}" 2>/dev/null || stat -f '%u:%g' "${src}" 2>/dev/null || echo unknown:unknown)"
        HOME_ITEMS_JSON="$(python3 -c 'import json,sys; a=json.loads(sys.argv[1]); a.append({"category":"home","user":sys.argv[2],"source":sys.argv[3],"backup_file":sys.argv[4],"sha256":sys.argv[5],"size":int(sys.argv[6]),"perm":sys.argv[7],"owner":sys.argv[8],"restore_result":"pending"}); print(json.dumps(a))' \
            "${HOME_ITEMS_JSON}" "${user}" "${src}" "${dst}" "${sha}" "${size}" "${perm}" "${owner}")"
        agentos_log_ok "export_manifest_home" "user=${user} size=${size} sha=${sha}"
    else
        agentos_log_info "export_manifest_home" "[dry-run] would tar ${src} → ${dst}"
        HOME_ITEMS_JSON="$(python3 -c 'import json,sys; a=json.loads(sys.argv[1]); a.append({"category":"home","user":sys.argv[2],"source":sys.argv[3],"backup_file":sys.argv[4],"sha256":null,"size":0,"perm":"dry-run","owner":"dry-run","restore_result":"pending","dry_run":True}); print(json.dumps(a))' \
            "${HOME_ITEMS_JSON}" "${user}" "${src}" "${dst}")"
    fi
done

# ── 2. PG 逻辑备份 ───────────────────────────────────────────────────────────
PG_ITEM_JSON="null"
if [[ "${INCLUDE_PG}" == "true" ]]; then
    PG_DUMP_FILE="${DATA_DIR}/pg/pg-dump.sql"
    PG_VERSION=""
    PG_SCHEMA_VERSION=""
    if command -v pg_dumpall >/dev/null 2>&1; then
        if [[ "${APPLY}" -eq 1 ]]; then
            if command -v pg_config >/dev/null 2>&1; then
                PG_VERSION="$(pg_config --version 2>/dev/null || true)"
            fi
            # schema 版本：查 agentos_schema_meta 表（若 PG 可连）
            if command -v psql >/dev/null 2>&1; then
                PG_SCHEMA_VERSION="$(psql -t -A -c 'SELECT version FROM agentos_schema_meta LIMIT 1' 2>/dev/null || echo "")"
            fi
            if pg_dumpall --file="${PG_DUMP_FILE}" 2>/dev/null; then
                sha="$(agentos_sha256 "${PG_DUMP_FILE}")"
                size="$(stat -c '%s' "${PG_DUMP_FILE}" 2>/dev/null || stat -f '%z' "${PG_DUMP_FILE}" 2>/dev/null || echo 0)"
                perm="$(stat -c '%a' "${PG_DUMP_FILE}" 2>/dev/null || stat -f '%Lp' "${PG_DUMP_FILE}" 2>/dev/null || echo 0)"
                PG_ITEM_JSON="$(python3 -c 'import json,sys; print(json.dumps({"category":"pg","backup_file":sys.argv[1],"pg_version":sys.argv[2] or None,"schema_version":sys.argv[3] or None,"sha256":sys.argv[4],"size":int(sys.argv[5]),"perm":sys.argv[6],"restore_result":"pending"}))' \
                    "${PG_DUMP_FILE}" "${PG_VERSION}" "${PG_SCHEMA_VERSION}" "${sha}" "${size}" "${perm}")"
                agentos_log_ok "export_manifest_pg" "size=${size} sha=${sha} pg_version=${PG_VERSION} schema=${PG_SCHEMA_VERSION}"
            else
                agentos_log_error "export_manifest_pg" "pg_dumpall failed"
                PG_ITEM_JSON="$(python3 -c 'import json; print(json.dumps({"category":"pg","backup_file":None,"error":"pg_dumpall failed","restore_result":"failed"}))')"
            fi
        else
            agentos_log_info "export_manifest_pg" "[dry-run] would run pg_dumpall → ${PG_DUMP_FILE}"
            PG_ITEM_JSON="$(python3 -c 'import json,sys; print(json.dumps({"category":"pg","backup_file":sys.argv[1],"pg_version":None,"schema_version":None,"sha256":None,"size":0,"perm":"dry-run","restore_result":"pending","dry_run":True}))' "${PG_DUMP_FILE}")"
        fi
    else
        agentos_log_warn "export_manifest_pg" "pg_dumpall not available; skipping PG backup"
        PG_ITEM_JSON="$(python3 -c 'import json; print(json.dumps({"category":"pg","backup_file":None,"error":"pg_dumpall not available","restore_result":"skipped"}))')"
    fi
fi

# ── 3. 设备身份：/etc/agentos/identity.json + /etc/agentos/certs/ ─────────────
IDENTITY_ITEMS_JSON="[]"
collect_identity_file() {
    local src="$1" cat="$2"
    if [[ ! -e "${src}" ]]; then return; fi
    if [[ "${APPLY}" -eq 1 ]]; then
        local dst="${DATA_DIR}/identity/${cat}/$(basename "${src}")"
        mkdir -p "$(dirname "${dst}")"
        cp -a "${src}" "${dst}" 2>/dev/null || { agentos_log_warn "export_manifest_identity" "cp failed: ${src}"; return; }
        local sha size perm
        sha="$(agentos_sha256 "${dst}")"
        size="$(stat -c '%s' "${dst}" 2>/dev/null || stat -f '%z' "${dst}" 2>/dev/null || echo 0)"
        perm="$(stat -c '%a' "${dst}" 2>/dev/null || stat -f '%Lp' "${dst}" 2>/dev/null || echo 0)"
        IDENTITY_ITEMS_JSON="$(python3 -c 'import json,sys; a=json.loads(sys.argv[1]); a.append({"category":"identity","source":sys.argv[2],"backup_file":sys.argv[3],"sha256":sys.argv[4],"size":int(sys.argv[5]),"perm":sys.argv[6],"restore_result":"pending"}); print(json.dumps(a))' \
            "${IDENTITY_ITEMS_JSON}" "${src}" "${dst}" "${sha}" "${size}" "${perm}")"
        agentos_log_ok "export_manifest_identity" "src=${src} sha=${sha}"
    else
        agentos_log_info "export_manifest_identity" "[dry-run] would copy ${src}"
        IDENTITY_ITEMS_JSON="$(python3 -c 'import json,sys; a=json.loads(sys.argv[1]); a.append({"category":"identity","source":sys.argv[2],"backup_file":None,"sha256":None,"size":0,"perm":"dry-run","restore_result":"pending","dry_run":True}); print(json.dumps(a))' \
            "${IDENTITY_ITEMS_JSON}" "${src}")"
    fi
}
if [[ -f /etc/agentos/identity.json ]]; then
    collect_identity_file /etc/agentos/identity.json file
fi
if [[ -d /etc/agentos/certs ]]; then
    while IFS= read -r f; do
        [[ -f "${f}" ]] && collect_identity_file "${f}" certs
    done < <(find /etc/agentos/certs -type f 2>/dev/null || true)
fi

# ── 4. 网络代理/存储策略 ─────────────────────────────────────────────────────
NETWORK_ITEMS_JSON="[]"
collect_network_file() {
    local src="$1"
    if [[ ! -f "${src}" ]]; then return; fi
    if [[ "${APPLY}" -eq 1 ]]; then
        local dst="${DATA_DIR}/network/$(basename "${src}")"
        cp -a "${src}" "${dst}" 2>/dev/null || { agentos_log_warn "export_manifest_network" "cp failed: ${src}"; return; }
        local sha size perm
        sha="$(agentos_sha256 "${dst}")"
        size="$(stat -c '%s' "${dst}" 2>/dev/null || stat -f '%z' "${dst}" 2>/dev/null || echo 0)"
        perm="$(stat -c '%a' "${dst}" 2>/dev/null || stat -f '%Lp' "${dst}" 2>/dev/null || echo 0)"
        NETWORK_ITEMS_JSON="$(python3 -c 'import json,sys; a=json.loads(sys.argv[1]); a.append({"category":"network","source":sys.argv[2],"backup_file":sys.argv[3],"sha256":sys.argv[4],"size":int(sys.argv[5]),"perm":sys.argv[6],"restore_result":"pending"}); print(json.dumps(a))' \
            "${NETWORK_ITEMS_JSON}" "${src}" "${dst}" "${sha}" "${size}" "${perm}")"
        agentos_log_ok "export_manifest_network" "src=${src} sha=${sha}"
    else
        agentos_log_info "export_manifest_network" "[dry-run] would copy ${src}"
        NETWORK_ITEMS_JSON="$(python3 -c 'import json,sys; a=json.loads(sys.argv[1]); a.append({"category":"network","source":sys.argv[2],"backup_file":None,"sha256":None,"size":0,"perm":"dry-run","restore_result":"pending","dry_run":True}); print(json.dumps(a))' \
            "${NETWORK_ITEMS_JSON}" "${src}")"
    fi
}
collect_network_file /etc/agentos/network-proxy.json
collect_network_file /etc/agentos/storage-policy.json

# ── 5. AGPK 列表 + 应用数据 ─────────────────────────────────────────────────
AGPK_ITEMS_JSON="[]"
if [[ "${INCLUDE_AGPK}" == "true" ]]; then
    AGPK_DIR=""
    for p in /data/@agpk /opt/agentos/agpk /var/lib/agentos/agpk; do
        if [[ -d "${p}" ]]; then AGPK_DIR="${p}"; break; fi
    done
    if [[ -n "${AGPK_DIR}" ]]; then
        while IFS= read -r agpk_id; do
            [[ -n "${agpk_id}" ]] || continue
            src="${AGPK_DIR}/${agpk_id}"
            [[ -d "${src}" ]] || continue
            # 读 agpk.json 的 version 与 payload hash（若存在）
            agpk_version=""
            agpk_payload_hash=""
            if [[ -f "${src}/agpk.json" ]]; then
                agpk_version="$(jq -r '.version // empty' "${src}/agpk.json" 2>/dev/null || true)"
                agpk_payload_hash="$(jq -r '.payload_sha256 // empty' "${src}/agpk.json" 2>/dev/null || true)"
            fi
            if [[ "${APPLY}" -eq 1 ]]; then
                dst="${DATA_DIR}/agpk/${agpk_id}.tar.gz"
                if tar -czf "${dst}" -C "${AGPK_DIR}" "${agpk_id}" 2>/dev/null; then
                    sha="$(agentos_sha256 "${dst}")"
                    size="$(stat -c '%s' "${dst}" 2>/dev/null || stat -f '%z' "${dst}" 2>/dev/null || echo 0)"
                    AGPK_ITEMS_JSON="$(python3 -c 'import json,sys; a=json.loads(sys.argv[1]); a.append({"category":"agpk","agpk_id":sys.argv[2],"version":sys.argv[3] or None,"source":sys.argv[4],"backup_file":sys.argv[5],"sha256":sys.argv[6],"payload_sha256":sys.argv[7] or None,"size":int(sys.argv[8]),"restore_result":"pending"}); print(json.dumps(a))' \
                        "${AGPK_ITEMS_JSON}" "${agpk_id}" "${agpk_version}" "${src}" "${dst}" "${sha}" "${agpk_payload_hash}" "${size}")"
                    agentos_log_ok "export_manifest_agpk" "id=${agpk_id} version=${agpk_version} sha=${sha}"
                else
                    agentos_log_warn "export_manifest_agpk" "tar failed for ${agpk_id}"
                fi
            else
                agentos_log_info "export_manifest_agpk" "[dry-run] would tar ${src}"
                AGPK_ITEMS_JSON="$(python3 -c 'import json,sys; a=json.loads(sys.argv[1]); a.append({"category":"agpk","agpk_id":sys.argv[2],"version":sys.argv[3] or None,"source":sys.argv[4],"backup_file":None,"sha256":None,"payload_sha256":sys.argv[5] or None,"size":0,"restore_result":"pending","dry_run":True}); print(json.dumps(a))' \
                    "${AGPK_ITEMS_JSON}" "${agpk_id}" "${agpk_version}" "${src}" "${agpk_payload_hash}")"
            fi
        done < <(ls -1 "${AGPK_DIR}" 2>/dev/null || true)
    else
        agentos_log_warn "export_manifest_agpk" "no AGPK directory found; skipping"
    fi
fi

# ── 6. unsupported /etc drift ────────────────────────────────────────────────
# 对比 /usr/share/agentos/vendor-etc-manifest.txt；若不存在则记录所有 /etc 修改
ETC_DRIFT_ITEMS_JSON="[]"
VENDOR_MANIFEST="/usr/share/agentos/vendor-etc-manifest.txt"
if [[ "${APPLY}" -eq 1 ]]; then
    ETC_DRIFT_ITEMS_JSON="$(python3 - "${DATA_DIR}/etc-drift" "${VENDOR_MANIFEST}" <<'PY'
import os, sys, hashlib, json, stat, pwd, grp

data_dir = sys.argv[1]
vendor_manifest = sys.argv[2]
os.makedirs(data_dir, exist_ok=True)

vendor_set = set()
if os.path.isfile(vendor_manifest):
    with open(vendor_manifest, "r", encoding="utf-8", errors="replace") as f:
        for line in f:
            line = line.strip()
            if line and not line.startswith("#"):
                vendor_set.add(line)

items = []
drift_list_path = os.path.join(data_dir, "etc-drift-list.txt")
seen = []
# 扫描 /etc 顶层与一级子目录的非 vendor 默认修改
for root, dirs, files in os.walk("/etc"):
    # 限制深度，避免过深
    depth = root.count(os.sep) - "/etc".count(os.sep)
    if depth >= 2:
        dirs[:] = []
        continue
    for fn in files:
        fp = os.path.join(root, fn)
        rel = os.path.relpath(fp, "/etc")
        rel = "/" + rel
        if rel in vendor_set:
            continue
        try:
            st = os.lstat(fp)
        except OSError:
            continue
        # 跳过 socket / fifo
        if stat.S_ISSOCK(st.st_mode) or stat.S_ISFIFO(st.st_mode):
            continue
        try:
            with open(fp, "rb") as f:
                data = f.read()
            sha = hashlib.sha256(data).hexdigest()
            size = len(data)
        except (OSError, PermissionError):
            sha = "unreadable"
            size = 0
        perm = oct(st.st_mode & 0o777)[2:].zfill(3)
        try:
            owner = f"{pwd.getpwuid(st.st_uid).pw_name}:{grp.getgrgid(st.st_gid).gr_name}"
        except (KeyError, OverflowError):
            owner = f"{st.st_uid}:{st.st_gid}"
        items.append({
            "category": "etc_drift",
            "path": rel,
            "sha256": sha,
            "size": size,
            "perm": perm,
            "owner": owner,
            "recovery_action": "manual_review",
            "restore_result": "pending",
        })
        seen.append(rel)

with open(drift_list_path, "w", encoding="utf-8") as f:
    for r in seen:
        f.write(r + "\n")
print(json.dumps(items))
PY
)"
    drift_count=$(echo "${ETC_DRIFT_ITEMS_JSON}" | python3 -c 'import json,sys; print(len(json.load(sys.stdin)))' 2>/dev/null || echo 0)
    agentos_log_ok "export_manifest_etc_drift" "items=${drift_count}"
else
    if [[ -f "${VENDOR_MANIFEST}" ]]; then
        agentos_log_info "export_manifest_etc_drift" "[dry-run] would scan /etc drift against ${VENDOR_MANIFEST}"
    else
        agentos_log_info "export_manifest_etc_drift" "[dry-run] would scan /etc drift (no vendor manifest, record all)"
    fi
    ETC_DRIFT_ITEMS_JSON="[]"
fi

# ── 写 export-manifest.json ──────────────────────────────────────────────────
MANIFEST_PATH="${BACKUP_TARGET}/export-manifest.json"
python3 - "${MANIFEST_PATH}" "${APPLY}" \
    "${HOME_ITEMS_JSON}" "${PG_ITEM_JSON}" "${IDENTITY_ITEMS_JSON}" \
    "${NETWORK_ITEMS_JSON}" "${AGPK_ITEMS_JSON}" "${ETC_DRIFT_ITEMS_JSON}" <<'PY'
import json, sys, datetime
(out, apply, home, pg, ident, net, agpk, drift) = sys.argv[1:9]
doc = {
    "schema": "agentos.legacy_export_manifest/v1",
    "generated_at": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
    "dry_run": apply == "0",
    "items": {
        "home": json.loads(home),
        "pg": json.loads(pg) if pg != "null" else None,
        "identity": json.loads(ident),
        "network": json.loads(net),
        "agpk": json.loads(agpk),
        "etc_drift": json.loads(drift),
    },
}
with open(out, "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2, ensure_ascii=False, sort_keys=True)
    f.write("\n")
print(f"OK: wrote {out}")
PY

if [[ "${APPLY}" -ne 1 ]]; then
    agentos_log_warn "export_manifest_dry_run" \
        "dry-run complete; pass --yes to actually write backup data; manifest=${MANIFEST_PATH}"
    exit "${AGENTOS_EXIT_OK}"
fi

agentos_log_ok "export_manifest_complete" "manifest=${MANIFEST_PATH}"
exit "${AGENTOS_EXIT_OK}"
