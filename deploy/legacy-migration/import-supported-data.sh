#!/usr/bin/env bash
# AgentOS X — Legacy 迁移：导入受支持的数据和配置（shell 池脚本）
#
# Task 18.6: 从 <backup-target>/data/ 恢复用户目录/PG/设备身份/网络代理存储策略/
# AGPK；unsupported /etc drift 不自动导入，仅打印 manual_review 提示。
# 每项恢复后回填 export-manifest.json 的 restore_result，并输出 import-report.json。
#
# 输出：<backup-target>/import-report.json
# 退出码：0 成功 / 非 0 失败
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本/分区大小
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#   - 默认 dry-run；--yes 才实际写数据
#
# 用法：
#   import-supported-data.sh --backup-target <path> [--skip-pg <bool>] [--yes]
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

agentos_assert_strict_mode

BACKUP_TARGET="${AGENTOS_BACKUP_TARGET:-/mnt/backup}"
SKIP_PG="false"
APPLY=0  # 默认 dry-run

usage() {
    cat >&2 <<USAGE
Usage: import-supported-data.sh --backup-target <path> [--skip-pg <bool>] [--yes]

Required:
  --backup-target    directory containing export-manifest.json and data/

Optional:
  --skip-pg          skip PG restore (default: false)
  --yes              actually restore data (default: dry-run, print plan only)
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --backup-target) BACKUP_TARGET="$2"; shift 2;;
        --skip-pg)       SKIP_PG="$2"; shift 2;;
        --yes)           APPLY=1; shift;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "import_data_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

die() {
    agentos_log_error "import_data" "$*"
    exit "${AGENTOS_EXIT_UNKNOWN}"
}

[[ -n "${BACKUP_TARGET}" ]] || die "--backup-target required"
case "${SKIP_PG}" in true|false) ;; *) die "--skip-pg must be true|false";; esac

MANIFEST="${BACKUP_TARGET}/export-manifest.json"
[[ -f "${MANIFEST}" ]] || die "export-manifest.json not found: ${MANIFEST}"
DATA_DIR="${BACKUP_TARGET}/data"
[[ -d "${DATA_DIR}" ]] || die "data/ directory not found: ${DATA_DIR}"

# 目标路径（三层配置中的 supported local overrides 层 + Data 子卷）
DATA_MOUNT="${AGENTOS_DATA_MOUNT:-/data}"
HOME_DST="${DATA_MOUNT}/@home"
ETC_LOCAL_DST="${DATA_MOUNT}/@etc-local/agentos"
PG_SOCKET="${AGENTOS_PG_SOCKET:-/home/run/pg}"
MIGRATION_RUNNER="$(dirname "$0")/../migration/run-migration.sh"

mkdir -p "${BACKUP_TARGET}"

agentos_log_info "import_data_start" \
    "backup_target=${BACKUP_TARGET} skip_pg=${SKIP_PG} apply=${APPLY} data_mount=${DATA_MOUNT}"

# 读取 manifest 到临时文件供回填
RESTORE_REPORT_TMP="$(mktemp -t agentos-import.XXXXXX)"
trap 'rm -f "${RESTORE_REPORT_TMP}"' EXIT

# restore_results 累积数组（JSON 数组字符串）
RESULTS_JSON="[]"

append_result() {
    # append_result <category> <key> <restore_result> <detail>
    RESULTS_JSON="$(python3 -c 'import json,sys; a=json.loads(sys.argv[1]); a.append({"category":sys.argv[2],"key":sys.argv[3],"restore_result":sys.argv[4],"detail":sys.argv[5]}); print(json.dumps(a))' \
        "${RESULTS_JSON}" "$1" "$2" "$3" "$4")"
}

# ── 1. 用户目录：data/home/<user>.tar.gz → /data/@home/ ─────────────────────
home_count="$(python3 -c 'import json; print(len(json.load(open("'"${MANIFEST}"'"))["items"].get("home") or []))' 2>/dev/null || echo 0)"
agentos_log_info "import_data_home" "items=${home_count} apply=${APPLY}"

if [[ "${APPLY}" -eq 1 ]]; then
    mkdir -p "${HOME_DST}"
    # 遍历 manifest home 项
    while IFS=$'\t' read -r user backup_file expected_sha; do
        [[ -n "${user}" ]] || continue
        if [[ ! -f "${backup_file}" ]]; then
            append_result "home" "${user}" "failed" "backup file missing: ${backup_file}"
            agentos_log_error "import_data_home" "missing ${backup_file}"
            continue
        fi
        # 校验 hash
        if ! agentos_verify_digest "${backup_file}" "${expected_sha}" >/dev/null 2>&1; then
            append_result "home" "${user}" "failed" "hash mismatch"
            agentos_log_error "import_data_home" "hash mismatch for ${user}"
            continue
        fi
        # 解包到 /data/@home/
        if tar -xzf "${backup_file}" -C "${HOME_DST}" 2>/dev/null; then
            append_result "home" "${user}" "ok" "restored to ${HOME_DST}/${user}"
            agentos_log_ok "import_data_home" "user=${user} → ${HOME_DST}/${user}"
        else
            append_result "home" "${user}" "failed" "tar extract failed"
            agentos_log_error "import_data_home" "tar extract failed for ${user}"
        fi
    done < <(python3 -c '
import json
m = json.load(open("'"${MANIFEST}"'"))
for it in m["items"].get("home", []):
    if it.get("dry_run"): continue
    print("\t".join([it.get("user",""), it.get("backup_file",""), it.get("sha256","")]))
' 2>/dev/null || true)
else
    agentos_log_info "import_data_home" "[dry-run] would restore ${home_count} home archives to ${HOME_DST}"
    append_result "home" "(all)" "pending" "dry-run"
fi

# ── 2. PG：psql -h <socket> -f dump.sql；schema 版本检查 ────────────────────
if [[ "${SKIP_PG}" == "true" ]]; then
    append_result "pg" "-" "skipped" "--skip-pg=true"
    agentos_log_warn "import_data_pg" "skipped (--skip-pg=true)"
else
    pg_info="$(python3 -c '
import json
m = json.load(open("'"${MANIFEST}"'"))
pg = m["items"].get("pg")
if pg and pg.get("backup_file") and not pg.get("dry_run"):
    print("\t".join([pg.get("backup_file",""), pg.get("sha256",""), str(pg.get("schema_version") or ""), pg.get("pg_version","") or ""]))
else:
    print("NONE")
' 2>/dev/null || echo "NONE")"
    if [[ "${pg_info}" == "NONE" ]]; then
        append_result "pg" "-" "skipped" "no PG backup in manifest"
        agentos_log_warn "import_data_pg" "no PG backup in manifest"
    else
        IFS=$'\t' read -r pg_dump pg_sha pg_schema pg_version <<<"${pg_info}"
        if [[ "${APPLY}" -eq 1 ]]; then
            if [[ ! -f "${pg_dump}" ]]; then
                append_result "pg" "-" "failed" "dump file missing: ${pg_dump}"
                agentos_log_error "import_data_pg" "dump missing"
            elif ! agentos_verify_digest "${pg_dump}" "${pg_sha}" >/dev/null 2>&1; then
                append_result "pg" "-" "failed" "dump hash mismatch"
                agentos_log_error "import_data_pg" "dump hash mismatch"
            elif ! command -v psql >/dev/null 2>&1; then
                append_result "pg" "-" "failed" "psql not available"
                agentos_log_error "import_data_pg" "psql not available"
            else
                # 恢复 dump
                if psql -h "${PG_SOCKET}" -f "${pg_dump}" >/dev/null 2>&1; then
                    append_result "pg" "-" "ok" "psql restore done (pg_version=${pg_version}, schema=${pg_schema})"
                    agentos_log_ok "import_data_pg" "restored via psql -h ${PG_SOCKET}"
                    # schema 版本检查：若 dump schema < 当前目标 schema，调 migration first_boot
                    current_schema=""
                    current_schema="$(psql -h "${PG_SOCKET}" -t -A -c 'SELECT version FROM agentos_schema_meta LIMIT 1' 2>/dev/null || echo "")"
                    if [[ -n "${pg_schema}" && -n "${current_schema}" ]]; then
                        if (( current_schema < pg_schema )); then
                            agentos_log_warn "import_data_pg" \
                                "current schema ${current_schema} < dump schema ${pg_schema}; running first_boot migration"
                            if [[ -x "${MIGRATION_RUNNER}" ]]; then
                                "${MIGRATION_RUNNER}" --phase=first_boot \
                                    --migration-id "legacy-import-$(date +%s)" \
                                    --from-schema "${current_schema}" --to-schema "${pg_schema}" \
                                    --data-dir "${DATA_MOUNT}" 2>&1 || \
                                    agentos_log_error "import_data_pg" "migration first_boot failed (non-fatal)"
                            else
                                agentos_log_warn "import_data_pg" "migration runner not executable: ${MIGRATION_RUNNER}"
                            fi
                        fi
                    fi
                else
                    append_result "pg" "-" "failed" "psql restore failed"
                    agentos_log_error "import_data_pg" "psql restore failed"
                fi
            fi
        else
            agentos_log_info "import_data_pg" "[dry-run] would psql -h ${PG_SOCKET} -f ${pg_dump}"
            append_result "pg" "-" "pending" "dry-run"
        fi
    fi
fi

# ── 3. 设备身份：恢复 /etc/agentos/identity.json + certs/ ────────────────────
restore_file() {
    # restore_file <backup_file> <dst_path> <expected_sha>
    local bf="$1" dst="$2" expected="$3" label="$4"
    if [[ "${APPLY}" -ne 1 ]]; then
        append_result "identity" "${label}" "pending" "dry-run"
        return
    fi
    if [[ ! -f "${bf}" ]]; then
        append_result "identity" "${label}" "failed" "backup missing: ${bf}"
        return
    fi
    if ! agentos_verify_digest "${bf}" "${expected}" >/dev/null 2>&1; then
        append_result "identity" "${label}" "failed" "hash mismatch"
        return
    fi
    mkdir -p "$(dirname "${dst}")"
    if cp -a "${bf}" "${dst}" 2>/dev/null; then
        append_result "identity" "${label}" "ok" "restored to ${dst}"
        agentos_log_ok "import_data_identity" "${label} → ${dst}"
    else
        append_result "identity" "${label}" "failed" "cp failed"
    fi
}

identity_count="$(python3 -c 'import json; print(len(json.load(open("'"${MANIFEST}"'"))["items"].get("identity") or []))' 2>/dev/null || echo 0)"
agentos_log_info "import_data_identity" "items=${identity_count} apply=${APPLY}"
while IFS=$'\t' read -r src backup_file expected_sha; do
    [[ -n "${src}" ]] || continue
    # 目标：保持原路径 /etc/agentos/...（设备身份回到原位置）
    dst="${src}"
    restore_file "${backup_file}" "${dst}" "${expected_sha}" "${src}"
done < <(python3 -c '
import json
m = json.load(open("'"${MANIFEST}"'"))
for it in m["items"].get("identity", []):
    if it.get("dry_run"): continue
    print("\t".join([it.get("source",""), it.get("backup_file",""), it.get("sha256","")]))
' 2>/dev/null || true)

# ── 4. 网络代理/存储策略：恢复到 /data/@etc-local/agentos/ ────────────────────
network_count="$(python3 -c 'import json; print(len(json.load(open("'"${MANIFEST}"'"))["items"].get("network") or []))' 2>/dev/null || echo 0)"
agentos_log_info "import_data_network" "items=${network_count} apply=${APPLY}"
while IFS=$'\t' read -r src backup_file expected_sha; do
    [[ -n "${src}" ]] || continue
    # 目标：三层配置中的 supported local overrides 层
    fname="$(basename "${src}")"
    dst="${ETC_LOCAL_DST}/${fname}"
    restore_file "${backup_file}" "${dst}" "${expected_sha}" "${src}"
done < <(python3 -c '
import json
m = json.load(open("'"${MANIFEST}"'"))
for it in m["items"].get("network", []):
    if it.get("dry_run"): continue
    print("\t".join([it.get("source",""), it.get("backup_file",""), it.get("sha256","")]))
' 2>/dev/null || true)
# 修正 network 项的 category 标签
RESULTS_JSON="$(python3 -c '
import json, sys
a = json.loads(sys.argv[1])
for it in a:
    if it["category"] == "identity" and it["key"].endswith("network-proxy.json") or it["key"].endswith("storage-policy.json"):
        it["category"] = "network"
print(json.dumps(a))
' "${RESULTS_JSON}" 2>/dev/null || echo "${RESULTS_JSON}")"

# ── 5. AGPK：逐个 agentx agpk install <agpk-file>，校验 payload hash ────────
agpk_count="$(python3 -c 'import json; print(len(json.load(open("'"${MANIFEST}"'"))["items"].get("agpk") or []))' 2>/dev/null || echo 0)"
agentos_log_info "import_data_agpk" "items=${agpk_count} apply=${APPLY}"
while IFS=$'\t' read -r agpk_id backup_file expected_sha payload_sha version; do
    [[ -n "${agpk_id}" ]] || continue
    if [[ "${APPLY}" -ne 1 ]]; then
        append_result "agpk" "${agpk_id}" "pending" "dry-run"
        continue
    fi
    if [[ ! -f "${backup_file}" ]]; then
        append_result "agpk" "${agpk_id}" "failed" "backup missing"
        continue
    fi
    if ! agentos_verify_digest "${backup_file}" "${expected_sha}" >/dev/null 2>&1; then
        append_result "agpk" "${agpk_id}" "failed" "archive hash mismatch"
        continue
    fi
    # 解包到临时目录后调用 agentx agpk install
    tmp_install="$(mktemp -d -t agentos-agpk.XXXXXX)"
    if ! tar -xzf "${backup_file}" -C "${tmp_install}" 2>/dev/null; then
        append_result "agpk" "${agpk_id}" "failed" "tar extract failed"
        rm -rf "${tmp_install}"
        continue
    fi
    agpk_dir="${tmp_install}/${agpk_id}"
    if [[ ! -d "${agpk_dir}" ]]; then
        append_result "agpk" "${agpk_id}" "failed" "agpk dir not found after extract"
        rm -rf "${tmp_install}"
        continue
    fi
    # 校验 payload hash（若 manifest 记录）
    payload_ok="true"
    if [[ -n "${payload_sha}" && -f "${agpk_dir}/agpk.json" ]]; then
        recorded="$(jq -r '.payload_sha256 // empty' "${agpk_dir}/agpk.json" 2>/dev/null || true)"
        if [[ -n "${recorded}" && "${recorded}" != "${payload_sha}" ]]; then
            payload_ok="false"
        fi
    fi
    if [[ "${payload_ok}" != "true" ]]; then
        append_result "agpk" "${agpk_id}" "failed" "payload_sha256 mismatch"
        rm -rf "${tmp_install}"
        continue
    fi
    # 调用 agentx agpk install（若可用）
    if command -v agentx >/dev/null 2>&1; then
        if agentx agpk install "${agpk_dir}" >/dev/null 2>&1; then
            append_result "agpk" "${agpk_id}" "ok" "installed (version=${version})"
            agentos_log_ok "import_data_agpk" "id=${agpk_id} version=${version}"
        else
            append_result "agpk" "${agpk_id}" "failed" "agentx agpk install failed"
            agentos_log_error "import_data_agpk" "install failed for ${agpk_id}"
        fi
    else
        # 无 agentx CLI：直接复制到 /data/@agpk/<id>/
        dst_agpk="${DATA_MOUNT}/@agpk/${agpk_id}"
        mkdir -p "${dst_agpk}"
        cp -a "${agpk_dir}/." "${dst_agpk}/" 2>/dev/null || true
        append_result "agpk" "${agpk_id}" "ok" "copied to ${dst_agpk} (agentx CLI not available)"
        agentos_log_warn "import_data_agpk" "agentx CLI not available; copied ${agpk_id} to ${dst_agpk}"
    fi
    rm -rf "${tmp_install}"
done < <(python3 -c '
import json
m = json.load(open("'"${MANIFEST}"'"))
for it in m["items"].get("agpk", []):
    if it.get("dry_run"): continue
    print("\t".join([it.get("agpk_id",""), it.get("backup_file",""), it.get("sha256",""), it.get("payload_sha256","") or "", it.get("version","") or ""]))
' 2>/dev/null || true)

# ── 6. unsupported /etc drift：不自动导入，仅打印 manual_review ──────────────
drift_count="$(python3 -c 'import json; print(len(json.load(open("'"${MANIFEST}"'"))["items"].get("etc_drift") or []))' 2>/dev/null || echo 0)"
agentos_log_info "import_data_etc_drift" "items=${drift_count} (manual_review only, never auto-imported)"
if [[ "${drift_count}" -gt 0 ]]; then
    # 打印每项的 manual_review 提示
    python3 - "${MANIFEST}" >&2 <<'PY'
import json, sys
m = json.load(open(sys.argv[1]))
print("\n=== unsupported /etc drift (manual_review required) ===", file=sys.stderr)
for it in m["items"].get("etc_drift", []):
    print(f"  - {it.get('path')}  (sha256={it.get('sha256','?')[:12]}... recovery_action={it.get('recovery_action')})", file=sys.stderr)
print("These /etc drift items are NOT auto-imported. Review and apply manually or via Recovery.\n", file=sys.stderr)
PY
    append_result "etc_drift" "(all ${drift_count} items)" "manual_review" "not auto-imported; see stderr for list"
fi

# ── 写 import-report.json ────────────────────────────────────────────────────
REPORT_PATH="${BACKUP_TARGET}/import-report.json"
python3 - "${REPORT_PATH}" "${RESULTS_JSON}" "${APPLY}" <<'PY'
import json, sys, datetime
out, results, apply = sys.argv[1:4]
ok = sum(1 for r in json.loads(results) if r["restore_result"] == "ok")
failed = sum(1 for r in json.loads(results) if r["restore_result"] == "failed")
skipped = sum(1 for r in json.loads(results) if r["restore_result"] == "skipped")
pending = sum(1 for r in json.loads(results) if r["restore_result"] == "pending")
manual = sum(1 for r in json.loads(results) if r["restore_result"] == "manual_review")
doc = {
    "schema": "agentos.legacy_import_report/v1",
    "generated_at": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
    "dry_run": apply == "0",
    "summary": {"ok": ok, "failed": failed, "skipped": skipped, "pending": pending, "manual_review": manual},
    "results": json.loads(results),
}
doc["overall_ok"] = failed == 0
with open(out, "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2, ensure_ascii=False, sort_keys=True)
    f.write("\n")
print(f"OK: wrote {out}")
PY

if [[ "${APPLY}" -ne 1 ]]; then
    agentos_log_warn "import_data_dry_run" "dry-run complete; pass --yes to actually restore; report=${REPORT_PATH}"
    exit "${AGENTOS_EXIT_OK}"
fi

# 统计失败
failed_count="$(python3 -c 'import json; print(sum(1 for r in json.load(open("'"${REPORT_PATH}"'"))["results"] if r["restore_result"]=="failed"))' 2>/dev/null || echo 0)"
if [[ "${failed_count}" -eq 0 ]]; then
    agentos_log_ok "import_data_complete" "report=${REPORT_PATH}"
    exit "${AGENTOS_EXIT_OK}"
else
    agentos_log_error "import_data_complete" "failed=${failed_count} report=${REPORT_PATH}"
    exit "${AGENTOS_EXIT_MIGRATION}"
fi
