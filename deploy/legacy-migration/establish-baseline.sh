#!/usr/bin/env bash
# AgentOS X — Legacy 迁移：建立新基线证据（shell 池脚本）
#
# Task 18.7: 迁移完成后收集新基线证据（脱敏，仅 hash/版本/元数据，不含私钥/
# token/邮件内容/用户文档）。该文件作为迁移完成证据，经宇验证后归档。
#
# 收集项：
#   - 当前槽位/version/source_sha（rauc status + /etc/os-release + composition.lock.json）
#   - Data 子卷列表与 hash
#   - PG schema 版本
#   - AGPK 列表
#   - 健康门禁结果（agentos-boot-commit 健康门禁或 agentx upgrade status）
#   - 设备身份 hash
#
# 输出：<backup-target>/baseline-evidence.json
# 退出码：0 成功 / 非 0 失败
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本/分区大小
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#   - 证据脱敏：仅 hash/版本/元数据；不含私钥/token/邮件/用户文档内容
#
# 用法：
#   establish-baseline.sh --backup-target <path>
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

agentos_assert_strict_mode

BACKUP_TARGET="${AGENTOS_BACKUP_TARGET:-/mnt/backup}"

usage() {
    cat >&2 <<USAGE
Usage: establish-baseline.sh --backup-target <path>

Required:
  --backup-target    directory where baseline-evidence.json will be written

Collects post-migration baseline evidence (redacted: hashes/metadata only).
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --backup-target) BACKUP_TARGET="$2"; shift 2;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "establish_baseline_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

die() {
    agentos_log_error "establish_baseline" "$*"
    exit "${AGENTOS_EXIT_UNKNOWN}"
}

[[ -n "${BACKUP_TARGET}" ]] || die "--backup-target required"
mkdir -p "${BACKUP_TARGET}"

DATA_MOUNT="${AGENTOS_DATA_MOUNT:-/data}"
COMPOSITION_LOCK="${AGENTOS_COMPOSITION_LOCK:-}"
# 探测 composition.lock.json
if [[ -z "${COMPOSITION_LOCK}" ]]; then
    for cand in \
        /etc/agentos-x/composition.lock.json \
        /run/agentos-x/composition.lock.json \
        /etc/agentos/composition.lock.json
    do
        if [[ -f "${cand}" ]]; then COMPOSITION_LOCK="${cand}"; break; fi
    done
fi

agentos_log_info "establish_baseline_start" \
    "backup_target=${BACKUP_TARGET} data_mount=${DATA_MOUNT} lock=${COMPOSITION_LOCK:-none}"

# ── 1. 当前槽位/version/source_sha ───────────────────────────────────────────
CURRENT_SLOT=""
RAUC_STATUS_RAW=""
if command -v rauc >/dev/null 2>&1; then
    RAUC_STATUS_RAW="$(rauc status 2>/dev/null || true)"
    CURRENT_SLOT="$(echo "${RAUC_STATUS_RAW}" | grep -iE "Activated:" | head -1 | sed -E 's/.*Activated:\s*//' | tr -d ' \n' || true)"
fi
[[ -n "${CURRENT_SLOT}" ]] || CURRENT_SLOT="unknown"

CURRENT_VERSION=""
if [[ -f /etc/os-release ]]; then
    CURRENT_VERSION="$(. /etc/os-release 2>/dev/null && echo "${VERSION_ID:-}" || true)"
fi

SOURCE_SHA=""
LOCK_DIGEST=""
LOCK_VERSION=""
if [[ -n "${COMPOSITION_LOCK}" && -f "${COMPOSITION_LOCK}" ]]; then
    SOURCE_SHA="$(jq -r '.source_sha // empty' "${COMPOSITION_LOCK}" 2>/dev/null || true)"
    LOCK_VERSION="$(jq -r '.version // empty' "${COMPOSITION_LOCK}" 2>/dev/null || true)"
    LOCK_DIGEST="$(agentos_sha256 "${COMPOSITION_LOCK}")"
fi
agentos_log_ok "establish_baseline_slot" \
    "slot=${CURRENT_SLOT} version=${CURRENT_VERSION:-?} source_sha=${SOURCE_SHA:-?}"

# ── 2. Data 子卷列表与 hash ──────────────────────────────────────────────────
# 脱敏：仅记录子卷名 + 摘要 hash（对子卷路径名列表做 sha256），不含子卷内容
SUBVOL_LIST=""
SUBVOL_HASH=""
if command -v btrfs >/dev/null 2>&1 && [[ -d "${DATA_MOUNT}" ]]; then
    SUBVOL_LIST="$(btrfs subvolume list "${DATA_MOUNT}" 2>/dev/null | awk '{print $NF}' | sort || true)"
    if [[ -n "${SUBVOL_LIST}" ]]; then
        SUBVOL_HASH="$(echo "${SUBVOL_LIST}" | sha256sum | awk '{print $1}')"
    fi
fi
agentos_log_ok "establish_baseline_subvols" "count=$(echo "${SUBVOL_LIST}" | grep -c . 2>/dev/null || echo 0) hash=${SUBVOL_HASH:-?}"

# ── 3. PG schema 版本 ────────────────────────────────────────────────────────
PG_SCHEMA_VERSION=""
PG_SOCKET="${AGENTOS_PG_SOCKET:-/home/run/pg}"
if command -v psql >/dev/null 2>&1; then
    PG_SCHEMA_VERSION="$(psql -h "${PG_SOCKET}" -t -A -c 'SELECT version FROM agentos_schema_meta LIMIT 1' 2>/dev/null || echo "")"
fi
[[ -n "${PG_SCHEMA_VERSION}" ]] || PG_SCHEMA_VERSION="unknown"
agentos_log_ok "establish_baseline_pg_schema" "version=${PG_SCHEMA_VERSION}"

# ── 4. AGPK 列表（仅 id/version，不含 payload 内容）──────────────────────────
AGPK_LIST_JSON="[]"
AGPK_DIR=""
for p in "${DATA_MOUNT}/@agpk" /data/@agpk /opt/agentos/agpk /var/lib/agentos/agpk; do
    if [[ -d "${p}" ]]; then AGPK_DIR="${p}"; break; fi
done
if [[ -n "${AGPK_DIR}" ]]; then
    while IFS= read -r agpk_id; do
        [[ -n "${agpk_id}" ]] || continue
        agpk_version=""
        agpk_payload_sha=""
        if [[ -f "${AGPK_DIR}/${agpk_id}/agpk.json" ]]; then
            agpk_version="$(jq -r '.version // empty' "${AGPK_DIR}/${agpk_id}/agpk.json" 2>/dev/null || true)"
            agpk_payload_sha="$(jq -r '.payload_sha256 // empty' "${AGPK_DIR}/${agpk_id}/agpk.json" 2>/dev/null || true)"
        fi
        AGPK_LIST_JSON="$(python3 -c 'import json,sys; a=json.loads(sys.argv[1]); a.append({"id":sys.argv[2],"version":sys.argv[3] or None,"payload_sha256":sys.argv[4] or None}); print(json.dumps(a))' \
            "${AGPK_LIST_JSON}" "${agpk_id}" "${agpk_version}" "${agpk_payload_sha}")"
    done < <(ls -1 "${AGPK_DIR}" 2>/dev/null || true)
elif command -v agentx >/dev/null 2>&1; then
    # 回退：agentx agpk list（仅 id）
    while IFS= read -r agpk_id; do
        [[ -n "${agpk_id}" ]] || continue
        AGPK_LIST_JSON="$(python3 -c 'import json,sys; a=json.loads(sys.argv[1]); a.append({"id":sys.argv[2],"version":None,"payload_sha256":None}); print(json.dumps(a))' \
            "${AGPK_LIST_JSON}" "${agpk_id}")"
    done < <(agentx agpk list 2>/dev/null || true)
fi
agpk_count="$(python3 -c 'import json; print(len(json.load(sys.stdin)))' <<<"${AGPK_LIST_JSON}" 2>/dev/null || echo 0)"
agentos_log_ok "establish_baseline_agpk" "count=${agpk_count}"

# ── 5. 健康门禁结果 ──────────────────────────────────────────────────────────
HEALTH_GATE_RESULT="unknown"
HEALTH_GATE_SOURCE=""
# 优先读 agentos-boot-commit 健康门禁结果文件
for hg in \
    /var/lib/agentos-x/health-gate-result.json \
    /run/agentos-x/health-gate-result.json \
    /var/lib/agentos/health-gate-result.json
do
    if [[ -f "${hg}" ]]; then
        # 仅记录 pass/fail + 文件 hash，不复制内容（脱敏）
        hg_pass="$(jq -r '.overall_pass // .pass // empty' "${hg}" 2>/dev/null || true)"
        if [[ -n "${hg_pass}" ]]; then
            HEALTH_GATE_RESULT="${hg_pass}"
            HEALTH_GATE_SOURCE="$(agentos_sha256 "${hg}")"
            break
        fi
    fi
done
# 回退：agentx upgrade status
if [[ "${HEALTH_GATE_RESULT}" == "unknown" ]] && command -v agentx >/dev/null 2>&1; then
    status_raw="$(agentx upgrade status 2>/dev/null || true)"
    if [[ -n "${status_raw}" ]]; then
        # phase=committed 视为健康门禁通过
        if echo "${status_raw}" | grep -qi "committed"; then
            HEALTH_GATE_RESULT="committed"
            HEALTH_GATE_SOURCE="agentx-upgrade-status"
        else
            HEALTH_GATE_RESULT="$(echo "${status_raw}" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("phase","unknown"))' 2>/dev/null || echo "unknown")"
            HEALTH_GATE_SOURCE="agentx-upgrade-status"
        fi
    fi
fi
agentos_log_ok "establish_baseline_health_gate" "result=${HEALTH_GATE_RESULT}"

# ── 6. 设备身份 hash（仅 hash，不含内容）──────────────────────────────────────
IDENTITY_HASH=""
IDENTITY_PATH=""
for p in /etc/agentos/identity.json /etc/agentos-x/identity.json; do
    if [[ -f "${p}" ]]; then
        IDENTITY_PATH="${p}"
        IDENTITY_HASH="$(agentos_sha256 "${p}")"
        break
    fi
done
agentos_log_ok "establish_baseline_identity" "hash=${IDENTITY_HASH:-?}"

# ── 写 baseline-evidence.json（脱敏：仅 hash/版本/元数据）─────────────────────
REPORT_PATH="${BACKUP_TARGET}/baseline-evidence.json"
python3 - "${REPORT_PATH}" \
    "${CURRENT_SLOT}" "${CURRENT_VERSION}" "${SOURCE_SHA}" \
    "${LOCK_DIGEST}" "${LOCK_VERSION}" "${COMPOSITION_LOCK:-}" \
    "${SUBVOL_HASH}" "${SUBVOL_LIST}" \
    "${PG_SCHEMA_VERSION}" \
    "${AGPK_LIST_JSON}" \
    "${HEALTH_GATE_RESULT}" "${HEALTH_GATE_SOURCE}" \
    "${IDENTITY_HASH}" "${IDENTITY_PATH}" <<'PY'
import json, sys, datetime
(out, slot, ver, ssha, ldig, lver, lock,
 svhash, svlist, pg_schema, agpk, hg, hg_src, id_hash, id_path) = sys.argv[1:17]
doc = {
    "schema": "agentos.legacy_baseline_evidence/v1",
    "generated_at": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
    "redaction": "hashes/metadata only; no private keys, tokens, email content, or user documents",
    "current_slot": slot or None,
    "current_version": ver or None,
    "source_sha": ssha or None,
    "composition_lock": {
        "path": lock or None,
        "sha256": ldig or None,
        "version": lver or None,
    },
    "data_subvolumes": {
        "sha256_of_list": svhash or None,
        "names": [s for s in svlist.splitlines() if s],
    },
    "pg_schema_version": pg_schema,
    "agpk_list": json.loads(agpk),
    "health_gate": {
        "result": hg,
        "source_digest_or_ref": hg_src or None,
    },
    "device_identity": {
        "path": id_path or None,
        "sha256": id_hash or None,
    },
}
with open(out, "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2, ensure_ascii=False, sort_keys=True)
    f.write("\n")
print(f"OK: wrote {out}")
PY

agentos_log_ok "establish_baseline_complete" \
    "report=${REPORT_PATH} slot=${CURRENT_SLOT} version=${CURRENT_VERSION:-?} source_sha=${SOURCE_SHA:-?}"
exit "${AGENTOS_EXIT_OK}"
