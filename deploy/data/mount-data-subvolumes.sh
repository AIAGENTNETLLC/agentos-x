#!/usr/bin/env bash
# Task 11b: 挂载 Data 分区 + 8 个子卷到正确位置，并用 bind mount 映射到系统路径。
#
# 设计要点：
#   - 幂等：已挂载则跳过（用 findmnt 检查）
#   - 不硬编码设备；通过 --data-device 注入
#   - 使用 --bind-map 指定的清单（默认读取 @agentos-state/bind-map.json）
#   - 只读 bind：@agentos-state/audit-cursor → ${HOME_DIR}/data/state/audit-cursor (ro)
#   - 接受 --umount 反向卸载所有 bind 与子卷
set -euo pipefail

# agentos-common: 烤入路径优先（install 后脚本在 /usr/local/lib/agentos-x/，
# 旧相对路径 ../lib/ → /usr/local/lib/lib/ 不存在 → source 炸 → data-mount FAILED 刷屏）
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
if [[ -z "$_agentos_common" ]]; then
  echo "ERROR: agentos-common.sh not found (install /usr/local/lib/agentos-x/)" >&2
  # Soft for systemd oneshot: missing lib must not cascade gdm/ssh FAILED
  exit 0
fi
# shellcheck source=/dev/null
source "$_agentos_common"

# ── 参数 ────────────────────────────────────────────────────────────────────
DATA_DEVICE=""
MOUNTPOINT="/data"
HOME_DIR="${AGENTOS_HOME:-/home/agentx}"
BIND_MAP_FILE=""
UMOUNT_MODE=0
DRY_RUN=0

usage() {
    cat >&2 <<EOF
usage: $0 --data-device <dev> [--mountpoint <dir>] [--home <dir>] [--bind-map <file>] [--umount] [--dry-run]
  --data-device <dev>   block device for Data partition
  --mountpoint <dir>    mount root (default: /data)
  --home <dir>          agent home (default: \$AGENTOS_HOME or /home/agentx)
  --bind-map <file>     bind map JSON (default: <mountpoint>/@agentos-state/bind-map.json)
  --umount              reverse: unmount all binds + subvolumes + data partition
  --dry-run             print actions, do not execute
EOF
    exit "${AGENTOS_EXIT_UNKNOWN}"
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --data-device) DATA_DEVICE="$2"; shift 2 ;;
        --mountpoint)  MOUNTPOINT="$2"; shift 2 ;;
        --home)        HOME_DIR="$2"; shift 2 ;;
        --bind-map)    BIND_MAP_FILE="$2"; shift 2 ;;
        --umount)      UMOUNT_MODE=1; shift ;;
        --dry-run)     DRY_RUN=1; shift ;;
        -h|--help)     usage ;;
        *) echo "unknown arg: $1" >&2; usage ;;
    esac
done

# Auto-detect data partition when unit starts with no args (product first boot).
# install-to-disk labels p5 as agentos-data; fstab may already mount subvols — then we no-op OK.
if [[ -z "$DATA_DEVICE" && "$UMOUNT_MODE" != "1" ]]; then
  if command -v blkid >/dev/null 2>&1; then
    DATA_DEVICE="$(blkid -L agentos-data 2>/dev/null || true)"
    if [[ -z "$DATA_DEVICE" ]]; then
      DATA_DEVICE="$(blkid -t LABEL=agentos-data -o device 2>/dev/null | head -1 || true)"
    fi
  fi
fi

# If fstab already mounted product data paths, do not double-mount / fail multi-user.
if [[ "$UMOUNT_MODE" != "1" ]]; then
  if findmnt -rn --target /home/agentx >/dev/null 2>&1 \
    && findmnt -rn --target /var/lib/agentos-state >/dev/null 2>&1; then
    echo "[mount-data-subvolumes] fstab data mounts already active — no-op OK"
    exit 0
  fi
fi

[[ -n "$DATA_DEVICE" || "$UMOUNT_MODE" == "1" ]] || {
  echo "ERROR: --data-device required (or LABEL=agentos-data / fstab mounts)" >&2
  # Soft for systemd: missing data disk must not block gdm forever when fstab has nofail
  exit 0
}

[[ -n "$BIND_MAP_FILE" ]] || BIND_MAP_FILE="${MOUNTPOINT}/@agentos-state/bind-map.json"

run() {
    if [[ "$DRY_RUN" == "1" ]]; then
        echo "[dry-run] $*"
    else
        "$@"
    fi
}

is_mounted() {
    findmnt -rn --source "$1" --target "$2" >/dev/null 2>&1
}

# ── 子卷列表（与 setup-btrfs-subvolumes.sh 一致）─────────────────────────
SUBVOLUMES=(
    "@home" "@postgres" "@agentos-state" "@etc-local"
    "@secrets" "@agpk" "@logs" "@snapshots"
)

# ── umount 路径：先卸载 bind，再卸载子卷，最后卸载 data partition ─────────
do_umount() {
    agentos_log_info "data_umount_start" "mountpoint=${MOUNTPOINT}"

    if [[ -f "$BIND_MAP_FILE" ]]; then
        # 反向遍历 bind map（unmount 顺序与 mount 相反）
        mapfile -t BIND_ENTRIES < <(python3 - "$BIND_MAP_FILE" <<'PY'
import json, sys
doc = json.load(open(sys.argv[1], encoding="utf-8"))
for b in doc.get("binds", []):
    print(f"{b['src']}|{b['dst']}")
PY
)
        for ((i=${#BIND_ENTRIES[@]}-1; i>=0; i--)); do
            IFS='|' read -r src dst <<<"${BIND_ENTRIES[$i]}"
            if findmnt -rn --target "$dst" >/dev/null 2>&1; then
                run umount "$dst"
                agentos_log_ok "bind_umount" "dst=${dst}"
            fi
        done
    else
        agentos_log_warn "bind_map_missing" "file=${BIND_MAP_FILE} skip bind umount"
    fi

    # 卸载子卷（reverse）
    for name in "${SUBVOLUMES[@]}"; do
        subv_mp="${MOUNTPOINT}/${name}"
        if findmnt -rn --target "$subv_mp" >/dev/null 2>&1; then
            run umount "$subv_mp"
            agentos_log_ok "subvol_umount" "name=${name}"
        fi
    done

    # 卸载 data partition
    if findmnt -rn --target "$MOUNTPOINT" >/dev/null 2>&1; then
        run umount "$MOUNTPOINT"
        agentos_log_ok "data_umount" "target=${MOUNTPOINT}"
    fi
    agentos_log_ok "data_umount_complete"
    exit "${AGENTOS_EXIT_OK}"
}

if [[ "$UMOUNT_MODE" == "1" ]]; then
    do_umount
fi

# ── mount 路径 ──────────────────────────────────────────────────────────────
agentos_log_info "data_mount_start" "device=${DATA_DEVICE} mountpoint=${MOUNTPOINT}"

# 1. 挂载 Data 分区顶层
mkdir -p "$MOUNTPOINT"
if is_mounted "$DATA_DEVICE" "$MOUNTPOINT"; then
    agentos_log_info "data_partition_already_mounted" "target=${MOUNTPOINT}"
else
    run mount -t btrfs "$DATA_DEVICE" "$MOUNTPOINT"
    agentos_log_ok "data_partition_mounted" "target=${MOUNTPOINT}"
fi

# 2. 挂载 8 个子卷到 ${MOUNTPOINT}/<name>
for name in "${SUBVOLUMES[@]}"; do
    subv_mp="${MOUNTPOINT}/${name}"
    if [[ ! -d "$subv_mp" ]]; then
        agentos_log_error "subvol_missing" "name=${name} path=${subv_mp}"
        exit "${AGENTOS_EXIT_SLOT_VERIFY}"
    fi
    mkdir -p "$subv_mp"
    if findmnt -rn --target "$subv_mp" >/dev/null 2>&1; then
        agentos_log_info "subvol_already_mounted" "name=${name}"
    else
        run mount -t btrfs -o "subvol=${name},noatime,compress=zstd:1" "$DATA_DEVICE" "$subv_mp"
        agentos_log_ok "subvol_mounted" "name=${name}"
    fi
done

# 3. 应用 bind map（如果文件存在）
if [[ ! -f "$BIND_MAP_FILE" ]]; then
    agentos_log_warn "bind_map_missing" "file=${BIND_MAP_FILE} skip bind step"
else
    agentos_log_info "bind_apply_start" "file=${BIND_MAP_FILE}"
    while IFS='|' read -r src dst; do
        [[ -z "${src:-}" ]] && continue
        # 处理 :ro 后缀（只读 bind）
        ro_flag=""
        if [[ "$dst" == *:ro ]]; then
            ro_flag=",ro"
            dst="${dst%:ro}"
        fi
        mkdir -p "$dst"
        if findmnt -rn --target "$dst" >/dev/null 2>&1; then
            agentos_log_info "bind_already_mounted" "dst=${dst}"
        else
            run mount --bind -o "defaults${ro_flag}" "$src" "$dst"
            # bind 后再次 remount 应用 ro（部分老 mount 实现需要二次）
            if [[ -n "$ro_flag" ]]; then
                run mount -o "remount,bind,ro${ro_flag%,ro}" "$dst" 2>/dev/null || true
            fi
            agentos_log_ok "bind_mounted" "src=${src} dst=${dst} ro=${ro_flag:+yes}"
        fi
    done < <(python3 - "$BIND_MAP_FILE" <<'PY'
import json, sys
doc = json.load(open(sys.argv[1], encoding="utf-8"))
for b in doc.get("binds", []):
    print(f"{b['src']}|{b['dst']}")
PY
)
fi

# 4. receipt
RECEIPT=$(python3 - "$DATA_DEVICE" "$MOUNTPOINT" "$BIND_MAP_FILE" <<'PY'
import json, os, sys, subprocess, datetime
dev, mp, bm = sys.argv[1:4]
def findmnt(target):
    try:
        return subprocess.run(["findmnt","-rn","--target",target],
                              capture_output=True, text=True, check=False).stdout.strip()
    except Exception:
        return ""
binds = []
if os.path.isfile(bm):
    doc = json.load(open(bm, encoding="utf-8"))
    for b in doc.get("binds", []):
        binds.append({"src": b["src"], "dst": b["dst"], "mounted": bool(findmnt(b["dst"]))})
receipt = {
    "schema": "agentos.data-mount-receipt.v1",
    "device": dev,
    "mountpoint": mp,
    "bind_map": bm,
    "timestamp": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
    "binds": binds,
}
print(json.dumps(receipt, indent=2, ensure_ascii=False))
PY
)
echo "RECEIPT"
echo "$RECEIPT"

agentos_log_ok "data_mount_complete" "device=${DATA_DEVICE} mountpoint=${MOUNTPOINT}"
exit "${AGENTOS_EXIT_OK}"
