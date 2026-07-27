#!/usr/bin/env bash
# Task 11: 在 Data 分区创建 Btrfs 文件系统与 8 个子卷，并写入 fstab 与 bind 映射。
#
# 设计要点：
#   - 不硬编码设备/挂载点；均通过 --data-device / --mountpoint 注入
#   - @secrets 权限独立：chmod 700 + owner root:root（其它子卷默认 755 root:root）
#   - @agentos-state 的 audit游标子目录只读 bind 到运行时路径（read-only bind mount）
#   - 运行期写入路径用 bind mount 显式映射到 Data 子卷：
#       /etc/local      → @etc-local
#       /var/log        → @logs
#       /home           → @home
#       <home>/data/pg  → @postgres
#       <home>/data/state → @agentos-state
#       <home>/data/secrets → @secrets
#       <home>/data/agpk → @agpk
#       <home>/data/snapshots → @snapshots
#   - 幂等：已存在的子卷跳过创建；已存在的 fstab 条目跳过追加
#   - --dry-run 仅打印计划，不执行破坏性操作
set -euo pipefail

# agentos-common: 烤入绝对路径优先（见 mount-data-subvolumes.sh）
_agentos_common=""
for _c in \
  /usr/local/lib/agentos-x/agentos-common.sh \
  /usr/local/lib/agentos-common.sh \
  "$(cd "$(dirname "$0")" 2>/dev/null && pwd)/agentos-common.sh" \
  "$(cd "$(dirname "$0")" 2>/dev/null && pwd)/../lib/agentos-common.sh"
do
  if [[ -n "$_c" && -f "$_c" ]]; then
    _agentos_common="$_c"
    break
  fi
done
[[ -n "$_agentos_common" ]] || { echo "ERROR: agentos-common.sh not found" >&2; exit 1; }
# shellcheck source=/dev/null
source "$_agentos_common"

# ── 参数 ────────────────────────────────────────────────────────────────────
DATA_DEVICE=""
MOUNTPOINT="/data"
DRY_RUN=0
HOME_DIR="${AGENTOS_HOME:-/home/agentx}"
LABEL="${AGENTOS_DATA_LABEL:-agentos-data}"

usage() {
    cat >&2 <<EOF
usage: $0 --data-device <dev> [--mountpoint <dir>] [--home <dir>] [--label <lbl>] [--dry-run]
  --data-device <dev>   block device for Data partition (e.g. /dev/disk/by-partlabel/agentos-data)
  --mountpoint <dir>    mount root for Data partition (default: /data)
  --home <dir>          agent home directory (default: \$AGENTOS_HOME or /home/agentx)
  --label <lbl>         btrfs filesystem label (default: agentos-data)
  --dry-run             print plan, do not mutate
EOF
    exit "${AGENTOS_EXIT_UNKNOWN}"
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --data-device) DATA_DEVICE="$2"; shift 2 ;;
        --mountpoint)  MOUNTPOINT="$2"; shift 2 ;;
        --home)        HOME_DIR="$2"; shift 2 ;;
        --label)       LABEL="$2"; shift 2 ;;
        --dry-run)     DRY_RUN=1; shift ;;
        -h|--help)     usage ;;
        *) echo "unknown arg: $1" >&2; usage ;;
    esac
done

[[ -n "$DATA_DEVICE" ]] || { echo "ERROR: --data-device required" >&2; usage; }

# 子卷定义：name | mount-subpath | owner | mode | ro-bind-target(optional)
# 注：mount-subpath 为相对于 MOUNTPOINT 的路径（含 @ 前缀）
SUBVOLUMES=(
    "@home|root:root|755|"
    "@postgres|postgres:postgres|700|"
    "@agentos-state|root:root|755|"
    "@etc-local|root:root|755|"
    "@secrets|root:root|700|"
    "@agpk|root:root|755|"
    "@logs|root:root|755|"
    "@snapshots|root:root|755|"
)

# 只读 bind 映射（@agentos-state 的部分内容）；src 相对 MOUNTPOINT，dst 绝对路径
# 当 dst 目录不存在时跳过（仅记录日志），仅在运行期 mount-data 阶段会创建
AGENTOS_STATE_RO_BINDS=(
    "@/agentos-state/audit-cursor|${HOME_DIR}/data/state/audit-cursor:ro"
)

# 运行期 bind 映射：src 相对 MOUNTPOINT（子卷顶层）→ dst 系统绝对路径
BIND_MAP=(
    "@/home|${HOME_DIR}"
    "@/postgres|${HOME_DIR}/data/pg"
    "@/agentos-state|${HOME_DIR}/data/state"
    "@/etc-local|/etc/local"
    "@/secrets|${HOME_DIR}/data/secrets"
    "@/agpk|${HOME_DIR}/data/agpk"
    "@/logs|/var/log"
    "@/snapshots|${HOME_DIR}/data/snapshots"
)

run() {
    if [[ "$DRY_RUN" == "1" ]]; then
        echo "[dry-run] $*"
    else
        "$@"
    fi
}

# ── 1. 创建 Btrfs 文件系统 ─────────────────────────────────────────────────
agentos_log_info "btrfs_format_start" "device=${DATA_DEVICE} label=${LABEL}"
if ! blkid -o value -s TYPE "$DATA_DEVICE" 2>/dev/null | grep -q btrfs; then
    run mkfs.btrfs -L "$LABEL" "$DATA_DEVICE"
    agentos_log_ok "btrfs_format_done" "device=${DATA_DEVICE}"
else
    agentos_log_info "btrfs_format_skip" "device=${DATA_DEVICE} already btrfs"
fi

# ── 2. 临时挂载以创建子卷 ──────────────────────────────────────────────────
TMP_MNT="${MOUNTPOINT}"
if findmnt -rn --source "$DATA_DEVICE" --target "${MOUNTPOINT}" >/dev/null 2>&1; then
    agentos_log_info "btrfs_mount_already" "target=${MOUNTPOINT}"
else
    run mkdir -p "${MOUNTPOINT}"
    run mount -t btrfs "$DATA_DEVICE" "${MOUNTPOINT}"
    agentos_log_ok "btrfs_mount_temp" "target=${MOUNTPOINT}"
fi

# ── 3. 创建 8 个子卷 ────────────────────────────────────────────────────────
agentos_log_info "subvol_create_start" "count=${#SUBVOLUMES[@]}"
for entry in "${SUBVOLUMES[@]}"; do
    IFS='|' read -r name owner mode _ro <<<"$entry"
    subv_path="${MOUNTPOINT}/${name}"
    if [[ -d "$subv_path" ]]; then
        agentos_log_info "subvol_skip" "name=${name}"
        continue
    fi
    run btrfs subvolume create "$subv_path"
    run chown "$owner" "$subv_path"
    run chmod "$mode" "$subv_path"
    agentos_log_ok "subvol_created" "name=${name} owner=${owner} mode=${mode}"
done

# ── 4. @secrets 权限独立（再次确认）───────────────────────────────────────
SECRETS_PATH="${MOUNTPOINT}/@secrets"
if [[ -d "$SECRETS_PATH" ]]; then
    run chown root:root "$SECRETS_PATH"
    run chmod 700 "$SECRETS_PATH"
    agentos_log_ok "secrets_perms_enforced" "path=${SECRETS_PATH} mode=700 owner=root:root"
fi

# ── 5. 创建 @agentos-state 的审计游标子目录（用于只读 bind）──────────────
AUDIT_CURSOR_DIR="${MOUNTPOINT}/@agentos-state/audit-cursor"
run mkdir -p "$AUDIT_CURSOR_DIR"
run chmod 755 "$AUDIT_CURSOR_DIR"

# ── 6. 写入 fstab 条目（幂等）──────────────────────────────────────────────
FSTAB="/etc/fstab"
FSTAB_TAG="# agentos-data begin"
FSTAB_END="# agentos-data end"

write_fstab_block() {
    if [[ ! -f "$FSTAB" ]]; then
        run touch "$FSTAB"
    fi
    # 删除已有块（幂等）
    if grep -q "^${FSTAB_TAG}$" "$FSTAB"; then
        run sed -i "/^${FSTAB_TAG}$/,/^${FSTAB_END}$/d" "$FSTAB"
    fi
    {
        echo "$FSTAB_TAG"
        echo "# Data partition + subvolumes (managed by setup-btrfs-subvolumes.sh)"
        echo "UUID=$(blkid -s UUID -o value "$DATA_DEVICE")  ${MOUNTPOINT}  btrfs  defaults,subvolid=0,noatime,compress=zstd:1  0  0"
        # 主挂载点之后子卷通过 subvol= 选项挂载到 .${name}/
        for entry in "${SUBVOLUMES[@]}"; do
            IFS='|' read -r name _o _m _r <<<"$entry"
            echo "UUID=$(blkid -s UUID -o value "$DATA_DEVICE")  ${MOUNTPOINT}/${name}  btrfs  defaults,subvol=${name},noatime,compress=zstd:1  0  0"
        done
        # 只读 bind（@agentos-state/audit-cursor → 运行期审计游标目录）
        echo "${MOUNTPOINT}/@agentos-state/audit-cursor  ${HOME_DIR}/data/state/audit-cursor  none  defaults,bind,ro  0  0"
        echo "$FSTAB_END"
    } >>"$FSTAB"
    agentos_log_ok "fstab_block_written" "fstab=${FSTAB}"
}

if [[ "$DRY_RUN" == "1" ]]; then
    echo "[dry-run] would replace fstab block between ${FSTAB_TAG}..${FSTAB_END}"
else
    write_fstab_block
fi

# ── 7. 输出 bind 映射清单（运行期 mount-data-subvolumes.sh 使用）──────────
BIND_MAP_FILE="${MOUNTPOINT}/@agentos-state/bind-map.json"
if [[ "$DRY_RUN" == "1" ]]; then
    echo "[dry-run] would write ${BIND_MAP_FILE}"
else
    mkdir -p "$(dirname "$BIND_MAP_FILE")"
    python3 - "$BIND_MAP_FILE" "$MOUNTPOINT" "$HOME_DIR" "${BIND_MAP[@]}" <<'PY'
import json, sys
out_path, mountpoint, home_dir = sys.argv[1:4]
binds = []
for arg in sys.argv[4:]:
    src, dst = arg.split("|", 1)
    src = src.replace("@/", f"{mountpoint}/") if src.startswith("@/") else src
    binds.append({"src": src, "dst": dst})
doc = {
    "schema": "agentos.bind-map.v1",
    "mountpoint": mountpoint,
    "home": home_dir,
    "binds": binds,
}
with open(out_path, "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2, ensure_ascii=False)
    f.write("\n")
PY
    agentos_log_ok "bind_map_written" "path=${BIND_MAP_FILE}"
fi

# ── 8. receipt ──────────────────────────────────────────────────────────────
RECEIPT=$(python3 - "$DATA_DEVICE" "$MOUNTPOINT" "$LABEL" "$HOME_DIR" <<'PY'
import json, os, sys, datetime, subprocess
dev, mp, label, home = sys.argv[1:5]
def sh(args):
    try:
        return subprocess.run(args, capture_output=True, text=True, check=False).stdout.strip()
    except Exception:
        return ""
subvols = []
for name in ("@home","@postgres","@agentos-state","@etc-local","@secrets","@agpk","@logs","@snapshots"):
    p = os.path.join(mp, name)
    subvols.append({"name": name, "path": p, "exists": os.path.isdir(p)})
doc = {
    "schema": "agentos.data-setup-receipt.v1",
    "device": dev,
    "mountpoint": mp,
    "label": label,
    "home": home,
    "uuid": sh(["blkid","-s","UUID","-o","value",dev]),
    "created_at": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
    "subvolumes": subvols,
    "secrets_perms": {"path": os.path.join(mp,"@secrets"), "mode": "700", "owner": "root:root"},
}
print(json.dumps(doc, indent=2, ensure_ascii=False))
PY
)
echo "RECEIPT"
echo "$RECEIPT"

agentos_log_ok "setup_btrfs_subvolumes_complete" "device=${DATA_DEVICE} mountpoint=${MOUNTPOINT}"
exit "${AGENTOS_EXIT_OK}"
