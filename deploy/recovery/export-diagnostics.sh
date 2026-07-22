#!/usr/bin/env bash
# AgentOS X — 诊断导出（shell 池脚本）
#
# 在 Recovery 环境（或运行系统）收集排障诊断信息并打包为脱敏的
# agentos-diagnostics-<timestamp>.tar.gz，供技术支持分析。收集范围：
#   - journal 中本次升级相关 unit（agentos-updated / rauc / agentos-boot-commit 等）
#   - RAUC slot status（rauc status 输出）
#   - bootloader selection 与 attempts（grubenv 关键字段）
#   - health gate 结果（最近一次健康检查输出文件 / unit 日志）
#   - composition lock 摘要（composition.lock.json 关键字段，私钥路径脱敏）
#   - AgentOS update 结构化事件（events.jsonl）+ 七层证据（evidence/*.jsonl）+ state.json
#
# 排除路径（绝不收集）：
#   - /data/@secrets/                （密钥子卷）
#   - /etc/agentos/certs/*.key       （私钥文件）
#   - /etc/agentos/*.token           （令牌文件）
#   - /home/*/Mail/                  （邮件内容）
#   - /home/*/.thunderbird/          （邮件客户端数据）
#   - /home/*/Documents/             （用户文档）
#
# 脱敏策略（redact 阶段处理所有文本产物）：
#   - PEM 私钥块（BEGIN/END PRIVATE KEY）整段替换为 [REDACTED-KEY]
#   - 含 password / secret / api_key / private_key / auth_token / client_secret
#     的 key=value / "key":"value" 行，值替换为 [REDACTED-TOKEN]
#   - Bearer 令牌（Authorization: Bearer <token> / token=<value>）替换为 [REDACTED-TOKEN]
#   - 邮箱地址替换为 [REDACTED-EMAIL]
#   - /home/<user>/ 路径替换为 /home/[REDACTED-USER]/
#   - 不收集 /home、/var/mail、用户文档内容
#
# 输出：${OUTPUT_DIR}/agentos-diagnostics-<timestamp>.tar.gz + redaction-report.json + diagnostic-receipt.json
#
# 契约：
#   - 顶部 MUST source agentos-common.sh（Recovery 镜像内位于 /usr/local/lib/agentos-x/）
#   - 不硬编码设备路径，均通过参数 / 环境变量注入
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#
# 用法：
#   export-diagnostics.sh --output <dir>
#     [--grubenv <path>]
#     [--composition-lock <path>]
#     [--since-days <N>]
#
# 环境变量：
#   AGENTOS_GRUBENV            grubenv 路径（默认自动探测）
#   AGENTOS_COMPOSITION_LOCK   composition.lock.json 路径（默认自动探测）
set -euo pipefail

# Recovery 镜像内 common lib 路径优先，开发环境回退到相对路径
if [[ -f /usr/local/lib/agentos-x/agentos-common.sh ]]; then
    source /usr/local/lib/agentos-x/agentos-common.sh
else
    source "$(dirname "$0")/../lib/agentos-common.sh"
fi

# ── 参数解析 ─────────────────────────────────────────────────────────────────
OUTPUT=""
GRUBENV="${AGENTOS_GRUBENV:-}"
COMPOSITION_LOCK="${AGENTOS_COMPOSITION_LOCK:-}"
SINCE_DAYS="3"

usage() {
    cat >&2 <<USAGE
Usage: export-diagnostics.sh --output <dir> \\
  [--grubenv <path>] [--composition-lock <path>] [--since-days <N>]

Required:
  --output            output directory for diagnostic-bundle.tar.gz

Optional:
  --grubenv           grubenv path (default: auto-detect / \$AGENTOS_GRUBENV)
  --composition-lock  composition.lock.json path (default: auto-detect / \$AGENTOS_COMPOSITION_LOCK)
  --since-days        journal lookback window in days (default: 3)

Environment:
  AGENTOS_GRUBENV           grubenv path
  AGENTOS_COMPOSITION_LOCK  composition.lock.json path
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --output)           OUTPUT="$2"; shift 2;;
        --grubenv)          GRUBENV="$2"; shift 2;;
        --composition-lock) COMPOSITION_LOCK="$2"; shift 2;;
        --since-days)       SINCE_DAYS="$2"; shift 2;;
        -h|--help)          usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "export_diagnostics_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

die() {
    agentos_log_error "export_diagnostics" "$*"
    exit "${AGENTOS_EXIT_UNKNOWN}"
}

[[ -n "${OUTPUT}" ]] || { echo "ERROR: --output required" >&2; usage; exit "${AGENTOS_EXIT_UNKNOWN}"; }
[[ "${SINCE_DAYS}" =~ ^[0-9]+$ && "${SINCE_DAYS}" -gt 0 ]] || die "--since-days must be a positive integer"

# ── 自动探测 grubenv / composition.lock ──────────────────────────────────────
detect_grubenv() {
    if [[ -n "${GRUBENV}" ]]; then echo "${GRUBENV}"; return; fi
    for cand in \
        /boot/grub/grubenv \
        /mnt/agentos-target/boot/grub/grubenv \
        /mnt/system/boot/grub/grubenv
    do
        [[ -f "${cand}" ]] && { echo "${cand}"; return; }
    done
    echo ""
}

detect_composition_lock() {
    if [[ -n "${COMPOSITION_LOCK}" ]]; then echo "${COMPOSITION_LOCK}"; return; fi
    for cand in \
        /etc/agentos-x/composition.lock.json \
        /run/agentos-x/composition.lock.json \
        /mnt/agentos-target/etc/agentos-x/composition.lock.json
    do
        [[ -f "${cand}" ]] && { echo "${cand}"; return; }
    done
    echo ""
}

GRUBENV="$(detect_grubenv)"
COMPOSITION_LOCK="$(detect_composition_lock)"

COLLECT_TS="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
STAGING="$(mktemp -d -t agentos-diag.XXXXXX)"
cleanup() { rm -rf "${STAGING}"; }
trap cleanup EXIT

mkdir -p "${OUTPUT}"
mkdir -p "${STAGING}/diagnostic"

agentos_log_info "export_diagnostics_start" \
    "output=${OUTPUT} grubenv=${GRUBENV:-none} lock=${COMPOSITION_LOCK:-none} since_days=${SINCE_DAYS}"

# ── 辅助：安全收集（命令失败不致命，记录后继续）─────────────────────────────
collect() {
    # collect <outfile-relative-path> <command...>
    local rel="$1"; shift
    local out="${STAGING}/diagnostic/${rel}"
    mkdir -p "$(dirname "${out}")"
    if "$@" >"${out}" 2>&1; then
        agentos_log_ok "collect" "${rel}"
    else
        agentos_log_warn "collect" "${rel} failed (exit $?)"
        echo "[collect failed: $*]" >>"${out}"
    fi
}

# ── 1. journal 升级相关 unit ─────────────────────────────────────────────────
if command -v journalctl >/dev/null 2>&1; then
    collect "journal/list-boots.txt" journalctl --list-boots --no-pager
    collect "journal/agentos-updated.txt" \
        journalctl -u agentos-updated.service --since "-${SINCE_DAYS} days" --no-pager
    collect "journal/rauc.txt" \
        journalctl -u rauc.service --since "-${SINCE_DAYS} days" --no-pager
    collect "journal/agentos-boot-commit.txt" \
        journalctl -u agentos-boot-commit.service --since "-${SINCE_DAYS} days" --no-pager
    collect "journal/health-gate.txt" \
        journalctl -u agentos-health-gate.service --since "-${SINCE_DAYS} days" --no-pager
    collect "journal/system-boot-errors.txt" \
        journalctl -b --no-pager -p err
else
    mkdir -p "${STAGING}/diagnostic/journal"
    echo "journalctl not available" > "${STAGING}/diagnostic/journal/unavailable.txt"
fi

# ── 2 & 3. RAUC slot status + bootloader selection/attempts ─────────────────
mkdir -p "${STAGING}/diagnostic/bootloader"
if [[ -n "${GRUBENV}" && -f "${GRUBENV}" ]]; then
    if command -v grub-editenv >/dev/null 2>&1; then
        collect "bootloader/grubenv.txt" grub-editenv "${GRUBENV}" list
    else
        # grub-editenv 不可用时直接拷贝（grubenv 是 key=value 文本）
        cp -a "${GRUBENV}" "${STAGING}/diagnostic/bootloader/grubenv.txt" 2>/dev/null || \
            echo "failed to copy grubenv" > "${STAGING}/diagnostic/bootloader/grubenv.txt"
    fi
else
    echo "grubenv not found (set --grubenv or AGENTOS_GRUBENV)" \
        > "${STAGING}/diagnostic/bootloader/grubenv-unavailable.txt"
fi

mkdir -p "${STAGING}/diagnostic/rauc"
if command -v rauc >/dev/null 2>&1; then
    collect "rauc/status.txt" rauc status
    collect "rauc/info.txt" rauc info
else
    echo "rauc not available" > "${STAGING}/diagnostic/rauc/unavailable.txt"
fi

# EFI boot entries（若可用）
if command -v efibootmgr >/dev/null 2>&1; then
    collect "bootloader/efibootmgr.txt" efibootmgr -v
fi

# ── 4. health gate 结果 ─────────────────────────────────────────────────────
mkdir -p "${STAGING}/diagnostic/health-gate"
HEALTH_GATE_FOUND=0
for hg in \
    /var/lib/agentos-x/health-gate-result.json \
    /run/agentos-x/health-gate-result.json
do
    if [[ -f "${hg}" ]]; then
        cp -a "${hg}" "${STAGING}/diagnostic/health-gate/$(basename "${hg}")"
        HEALTH_GATE_FOUND=1
    fi
done
if [[ "${HEALTH_GATE_FOUND}" -eq 0 ]]; then
    echo "no health-gate-result.json found" \
        > "${STAGING}/diagnostic/health-gate/unavailable.txt"
fi

# ── 5. composition lock 摘要 ────────────────────────────────────────────────
mkdir -p "${STAGING}/diagnostic/composition"
if [[ -n "${COMPOSITION_LOCK}" && -f "${COMPOSITION_LOCK}" ]]; then
    # 直接拷贝（后续 redact 会脱敏敏感字段）
    cp -a "${COMPOSITION_LOCK}" "${STAGING}/diagnostic/composition/composition.lock.json"
    # 摘要（关键字段，不含私钥内容）
    if command -v jq >/dev/null 2>&1; then
        collect "composition/summary.txt" \
            jq '{edition,arch,hardware_class,version,ota_version,signing_trust,rollback_safe}' \
            "${COMPOSITION_LOCK}"
    fi
else
    echo "composition.lock.json not found (set --composition-lock or AGENTOS_COMPOSITION_LOCK)" \
        > "${STAGING}/diagnostic/composition/unavailable.txt"
fi

# ── 6. 系统基本信息（不涉敏感）──────────────────────────────────────────────
mkdir -p "${STAGING}/diagnostic/system"
collect "system/uname.txt" uname -a
collect "system/lsblk.txt" lsblk -o NAME,SIZE,TYPE,FSTYPE,PARTLABEL,MOUNTPOINT
collect "system/uptime.txt" uptime
collect "system/disk-free.txt" df -h
if command -v dmidecode >/dev/null 2>&1; then
    collect "system/dmi.txt" dmidecode -t system
fi

# ── 7. AgentOS update 结构化事件 + 七层证据 + 状态文件 ───────────────────────
# Spec Task 19: 收集 events.jsonl / evidence/*.jsonl / state.json
# 设备 id 已在写入时由 redact_device_id() 脱敏；此处额外走 redact 阶段
# 以防漏网（如 extra 字段内的路径）。
mkdir -p "${STAGING}/diagnostic/agentos-update"
UPDATE_STATE_DIR="/var/lib/agentos-update"
if [[ -f "${UPDATE_STATE_DIR}/events.jsonl" ]]; then
    cp -a "${UPDATE_STATE_DIR}/events.jsonl" \
        "${STAGING}/diagnostic/agentos-update/events.jsonl"
else
    echo "events.jsonl not found at ${UPDATE_STATE_DIR}/events.jsonl" \
        > "${STAGING}/diagnostic/agentos-update/events-unavailable.txt"
fi
if [[ -f "${UPDATE_STATE_DIR}/state.json" ]]; then
    cp -a "${UPDATE_STATE_DIR}/state.json" \
        "${STAGING}/diagnostic/agentos-update/state.json"
fi
if [[ -d "${UPDATE_STATE_DIR}/evidence" ]]; then
    mkdir -p "${STAGING}/diagnostic/agentos-update/evidence"
    # 拷贝所有 per-layer JSONL + 聚合报告（均已脱敏，但 redact 阶段会再过一遍）
    cp -a "${UPDATE_STATE_DIR}/evidence/"*.jsonl \
        "${STAGING}/diagnostic/agentos-update/evidence/" 2>/dev/null || true
    cp -a "${UPDATE_STATE_DIR}/evidence/"evidence-report-*.json \
        "${STAGING}/diagnostic/agentos-update/evidence/" 2>/dev/null || true
else
    echo "evidence directory not found at ${UPDATE_STATE_DIR}/evidence" \
        > "${STAGING}/diagnostic/agentos-update/evidence-unavailable.txt"
fi
# 显式记录排除路径（证明未收集敏感目录）
cat > "${STAGING}/diagnostic/agentos-update/excluded-paths.txt" <<EXCLUDE
# The following paths are explicitly NOT collected by this script:
/data/@secrets/
/etc/agentos/certs/*.key
/etc/agentos/*.token
/home/*/Mail/
/home/*/.thunderbird/
/home/*/Documents/
EXCLUDE

# ── 脱敏：遍历所有文本产物，移除私钥/敏感值/邮箱/令牌/用户路径 ─────────────
# Spec Task 19.4: 诊断包默认脱敏；不含私钥/token/邮件内容/用户文档
REDACT_LOG="${STAGING}/diagnostic/redact.log"
REDACTION_REPORT="${STAGING}/diagnostic/redaction-report.json"
python3 - "${STAGING}/diagnostic" "${REDACT_LOG}" "${REDACTION_REPORT}" <<'PY'
import os, re, sys, json

root = sys.argv[1]
log_path = sys.argv[2]
report_path = sys.argv[3]

# 统计各类脱敏命中次数
stats = {
    "private_key_blocks": 0,
    "sensitive_kv": 0,
    "bearer_tokens": 0,
    "emails": 0,
    "home_paths": 0,
}
redacted_files = []

# 私钥块（多行，PEM 格式）→ [REDACTED-KEY]
privkey_re = re.compile(
    r"-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----",
    re.DOTALL,
)
# 敏感 key=value / "key":"value"（兼容 JSON / shell / ini）
# 匹配 password / passwd / secret / api_key / apikey / private_key
# / auth_token / client_secret，后跟 : 或 =，再跟可选引号 + 值
# → 值替换为 [REDACTED-TOKEN]
sensitive_kv_re = re.compile(
    r'(?i)(["\']?(?:password|passwd|secret|api[_-]?key|private[_-]?key'
    r'|auth[_-]?token|client[_-]?secret)["\']?\s*[:=]\s*["\']?)'
    r'([^\s"\',}]+)',
)
# Bearer 令牌：Authorization: Bearer <token> → Authorization: Bearer [REDACTED-TOKEN]
bearer_re = re.compile(
    r'(Authorization\s*:\s*Bearer\s+)([A-Za-z0-9._\-+/=]+)',
    re.IGNORECASE,
)
# token=<value>（shell/ini 风格，区别于 sensitive_kv_re 的更宽松匹配）
token_kv_re = re.compile(
    r'(?i)(\btoken\s*=\s*)([^\s"\',}]+)',
)
# 邮箱地址 → [REDACTED-EMAIL]
email_re = re.compile(r"[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}")
# /home/<user>/ 路径 → /home/[REDACTED-USER]/
home_path_re = re.compile(r"/home/([^/\s\"']+)/")


def redact_text(text):
    text, n = privkey_re.subn("[REDACTED-KEY]", text)
    stats["private_key_blocks"] += n
    text, n = sensitive_kv_re.subn(
        lambda m: m.group(1) + "[REDACTED-TOKEN]", text
    )
    stats["sensitive_kv"] += n
    text, n = bearer_re.subn(
        lambda m: m.group(1) + "[REDACTED-TOKEN]", text
    )
    stats["bearer_tokens"] += n
    text, n = token_kv_re.subn(
        lambda m: m.group(1) + "[REDACTED-TOKEN]", text
    )
    stats["bearer_tokens"] += n
    text, n = email_re.subn("[REDACTED-EMAIL]", text)
    stats["emails"] += n
    text, n = home_path_re.subn("/home/[REDACTED-USER]/", text)
    stats["home_paths"] += n
    return text


for dirpath, _, files in os.walk(root):
    for fn in files:
        fp = os.path.join(dirpath, fn)
        if not os.path.isfile(fp):
            continue
        # 仅处理 UTF-8 文本（跳过二进制）
        try:
            with open(fp, "r", encoding="utf-8", errors="strict") as f:
                orig = f.read()
        except (UnicodeDecodeError, OSError):
            continue
        new = redact_text(orig)
        if new != orig:
            with open(fp, "w", encoding="utf-8") as f:
                f.write(new)
            redacted_files.append(os.path.relpath(fp, root))

# redact.log（legacy 兼容）
with open(log_path, "w", encoding="utf-8") as f:
    json.dump(
        {
            "schema": "agentos.diag_redact_log/v1",
            "files_redacted": len(redacted_files),
            "files": sorted(redacted_files),
        },
        f, indent=2, ensure_ascii=False,
    )
    f.write("\n")

# redaction-report.json（spec Task 19.4）
with open(report_path, "w", encoding="utf-8") as f:
    json.dump(
        {
            "schema": "agentos.redaction_report/v1",
            "files_redacted": len(redacted_files),
            "files": sorted(redacted_files),
            "redactions": stats,
            "policy": "private keys → [REDACTED-KEY]; tokens/secrets → [REDACTED-TOKEN]; emails → [REDACTED-EMAIL]; /home/<user>/ → /home/[REDACTED-USER]/",
            "excluded_paths": [
                "/data/@secrets/",
                "/etc/agentos/certs/*.key",
                "/etc/agentos/*.token",
                "/home/*/Mail/",
                "/home/*/.thunderbird/",
                "/home/*/Documents/",
            ],
        },
        f, indent=2, ensure_ascii=False,
    )
    f.write("\n")
print(f"redacted {len(redacted_files)} files")
PY

agentos_log_ok "export_diagnostics_redact" "see ${REDACT_LOG} + ${REDACTION_REPORT}"

# ── 写 manifest（收集元数据）─────────────────────────────────────────────────
MANIFEST="${STAGING}/diagnostic/MANIFEST.json"
python3 - "${MANIFEST}" "${COLLECT_TS}" "${GRUBENV:-none}" "${COMPOSITION_LOCK:-none}" "${SINCE_DAYS}" <<'PY'
import json, os, sys
(ts, grubenv, lock, since) = sys.argv[1:]
doc = {
    "schema": "agentos.diagnostic_manifest/v1",
    "collected_at": ts,
    "grubenv": grubenv,
    "composition_lock": lock,
    "since_days": int(since),
    "collect_host": os.uname().nodename,
}
with open(sys.argv[1], "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2, ensure_ascii=False)
    f.write("\n")
PY

# ── 打包 agentos-diagnostics-<timestamp>.tar.gz ──────────────────────────────
# Spec Task 19.4: 时间戳化输出名，避免覆盖历史诊断包
BUNDLE_TS="$(date -u +%Y%m%dT%H%M%SZ)"
BUNDLE="${OUTPUT}/agentos-diagnostics-${BUNDLE_TS}.tar.gz"
# 删除旧产物（仅清同名；历史时间戳的包保留）
rm -f "${BUNDLE}"
tar -czf "${BUNDLE}" -C "${STAGING}" diagnostic

BUNDLE_SHA256="$(agentos_sha256 "${BUNDLE}")"
BUNDLE_SIZE="$(stat -c '%s' "${BUNDLE}" 2>/dev/null || stat -f '%z' "${BUNDLE}")"

# ── 输出 receipt ─────────────────────────────────────────────────────────────
RECEIPT="${OUTPUT}/diagnostic-receipt.json"
python3 - "${RECEIPT}" "${COLLECT_TS}" "${BUNDLE}" "${BUNDLE_SIZE}" "${BUNDLE_SHA256}" \
    "${GRUBENV:-none}" "${COMPOSITION_LOCK:-none}" "${SINCE_DAYS}" <<'PY'
import json, sys
(ts, bundle, size, sha, grubenv, lock, since) = sys.argv[1:]
doc = {
    "schema": "agentos.diagnostic_receipt/v1",
    "collected_at": ts,
    "bundle": {
        "path": bundle,
        "size": int(size),
        "sha256": sha,
    },
    "inputs": {
        "grubenv": grubenv,
        "composition_lock": lock,
        "since_days": int(since),
    },
    "includes": [
        "journal (agentos-updated/rauc/agentos-boot-commit/health-gate)",
        "RAUC slot status + bootloader (grubenv/efibootmgr)",
        "health-gate-result.json",
        "composition.lock.json summary",
        "system info (uname/lsblk/uptime/df/dmi)",
        "agentos-update/events.jsonl + evidence/*.jsonl + state.json",
    ],
    "excludes": [
        "/data/@secrets/",
        "/etc/agentos/certs/*.key",
        "/etc/agentos/*.token",
        "/home/*/Mail/",
        "/home/*/.thunderbird/",
        "/home/*/Documents/",
    ],
    "redaction": "private keys → [REDACTED-KEY]; tokens/secrets → [REDACTED-TOKEN]; emails → [REDACTED-EMAIL]; /home/<user>/ → /home/[REDACTED-USER]/; see redaction-report.json for counts",
}
with open(sys.argv[1], "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2, ensure_ascii=False)
    f.write("\n")
print(f"OK: wrote {sys.argv[1]}")
PY

agentos_log_ok "export_diagnostics_complete" \
    "bundle=${BUNDLE} size=${BUNDLE_SIZE} sha256=${BUNDLE_SHA256} receipt=${RECEIPT}"

exit "${AGENTOS_EXIT_OK}"
