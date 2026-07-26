#!/usr/bin/env bash
# AgentOS X · base-security · 方案 B 真源同步器
#
# 从 Ubuntu archive 动态查询 noble-security / noble-updates 的 tip 版本，
# 重写 package-pins.json。从此 pin 文件 = 生成物，版本号不再手维护。
#
# 真源 = 本脚本内的「要钉的包名清单」+ suite/arch/mirror 参数。
# 手维护版本号的时代结束于 v2.2（方案 B）。
#
# 用法：
#   bash sync-pins-from-archive.sh                      # 默认 suite=noble arch=amd64 mirror=tuna
#   bash sync-pins-from-archive.sh --dry-run            # 只打印将要写入的 json，不落盘
#   bash sync-pins-from-archive.sh --suite noble --arch amd64 --mirror https://...
#
# 必须在有 apt-get 的 Debian/Ubuntu 构建机上执行（宇 / 斯巴达 / bake runner）。
# 本机 macOS 仅用于审阅 diff，不要在此跑同步。
set -euo pipefail

SELF_DIR="$(cd "$(dirname "$0")" && pwd)"

SUITE="${BASE_SECURITY_SUITE:-noble}"
ARCH="${BASE_SECURITY_ARCH:-amd64}"
# tuna 偶发 403；默认优先 ustc/aliyun，可用 AGENTOS_BASE_APT_MIRROR 覆盖
MIRROR="${AGENTOS_BASE_APT_MIRROR:-}"
OUT_JSON="${BASE_SECURITY_PINS_OUT:-$SELF_DIR/package-pins.json}"
DRY_RUN=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --suite)  SUITE="$2";  shift 2 ;;
    --arch)   ARCH="$2";   shift 2 ;;
    --mirror) MIRROR="$2"; shift 2 ;;
    --out)    OUT_JSON="$2"; shift 2 ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h|--help)
      sed -n '1,20p' "$0"
      exit 0
      ;;
    *) echo "ERR: unknown arg: $1" >&2; exit 2 ;;
  esac
done

log() { echo "[sync-pins] $*"; }
die() { echo "[sync-pins] ERR: $*" >&2; exit 1; }

command -v apt-get   >/dev/null 2>&1 || die "apt-get required (run on Ubuntu/Debian builder)"
command -v apt-cache >/dev/null 2>&1 || die "apt-cache required"
command -v python3   >/dev/null 2>&1 || die "python3 required"

# 候选镜像（先显式 MIRROR，再国内可用源）
MIRROR_CANDIDATES=()
if [ -n "$MIRROR" ]; then
  MIRROR_CANDIDATES+=("$MIRROR")
fi
MIRROR_CANDIDATES+=(
  "https://mirrors.ustc.edu.cn/ubuntu"
  "https://mirrors.aliyun.com/ubuntu"
  "https://mirrors.tuna.tsinghua.edu.cn/ubuntu"
  "http://archive.ubuntu.com/ubuntu"
)

# ── 要钉的包名清单（真源 · 不再有版本号）─────────────────────────────
# 分类与 package-pins.json 的 packages.{common,desktop,server,optional_headers} 对应。
# 新增/移除包 = 改这里 + commit，不再去改 json。
#
# 内核 ABI 包（linux-image-6.8.0-XXX-generic / linux-modules-6.8.0-XXX-generic）
# 不在此写死——由 linux-image-generic 的 Depends 动态解析。
PIN_COMMON_NAMES=(
  tar
  linux-image-generic
)
PIN_DESKTOP_NAMES=(
  ntfs-3g
  libntfs-3g89t64
)
PIN_SERVER_NAMES=()
PIN_OPTIONAL_HEADERS_NAMES=(
  linux-headers-generic
)

# ── 沙盒 apt root（不污染主机）────────────────────────────────────
WORK="$(mktemp -d "${TMPDIR:-/tmp}/agentos-sync-pins.XXXXXX")"
cleanup() { rm -rf "$WORK"; }
trap cleanup EXIT
mkdir -p "$WORK/etc/apt/sources.list.d" \
  "$WORK/var/lib/apt/lists/partial" \
  "$WORK/var/cache/apt/archives/partial" \
  "$WORK/etc/apt/preferences.d" \
  "$WORK/etc/apt/apt.conf.d"

# 勿把 sourceparts 指到主机 /dev/null（部分沙盒报 RealFileExists / 无 /dev/null）
# 使用空目录 + 显式 sourcelist 即可。
APT_BASE_OPTS=(
  -o "Dir::Etc::sourcelist=$WORK/sources.list"
  -o "Dir::Etc::sourceparts=$WORK/etc/apt/sources.list.d"
  -o "Dir::Etc::preferencesparts=$WORK/etc/apt/preferences.d"
  -o "Dir::Etc::parts=$WORK/etc/apt/apt.conf.d"
  -o "Dir::State=$WORK/var/lib/apt"
  -o "Dir::State::lists=$WORK/var/lib/apt/lists"
  -o "Dir::Cache=$WORK/var/cache/apt"
  -o "Dir::Cache::archives=$WORK/var/cache/apt/archives"
  -o "APT::Architecture=$ARCH"
  -o "Acquire::Languages=none"
  -o "Acquire::Retries=2"
)

# 选第一个能 apt-get update 的镜像
MIRROR=""
UPDATE_OK=0
for try in "${MIRROR_CANDIDATES[@]}"; do
  log "try mirror: $try"
  cat >"$WORK/sources.list" <<EOF
deb [arch=${ARCH}] ${try} ${SUITE} main universe
deb [arch=${ARCH}] ${try} ${SUITE}-security main universe
deb [arch=${ARCH}] ${try} ${SUITE}-updates main universe
EOF
  APT_OPTS=("${APT_BASE_OPTS[@]}")
  if apt-get "${APT_OPTS[@]}" update -qq 2>"$WORK/apt-update.err"; then
    MIRROR="$try"
    UPDATE_OK=1
    log "apt-get update OK suite=$SUITE arch=$ARCH mirror=$MIRROR"
    break
  fi
  log "mirror failed: $try ($(head -c 200 "$WORK/apt-update.err" | tr '\n' ' '))"
done
[[ "$UPDATE_OK" -eq 1 ]] || die "apt-get update failed on all mirrors (network / suite wrong?)"

# candidate_version <pkg> — 沙盒内查 tip；找不到返回空
candidate_version() {
  local pkg="$1"
  apt-cache "${APT_OPTS[@]}" policy "$pkg" 2>/dev/null \
    | awk '/Candidate:/ {print $2; exit}'
}

# depends_field <pkg> — 拿 Depends 行（用于解析 linux-image-generic 的 ABI 包名）
depends_field() {
  local pkg="$1"
  apt-cache "${APT_OPTS[@]}" show "$pkg" 2>/dev/null \
    | awk -F': ' '/^Depends:/ {print $2; exit}'
}

# ── 解析内核 ABI（linux-image-6.8.0-XXX-generic 是滚动的）────────────
log "resolving kernel ABI from linux-image-generic Depends"
KERNEL_DEPENDS="$(depends_field linux-image-generic)"
[[ -n "$KERNEL_DEPENDS" ]] || die "linux-image-generic has no Depends in $SUITE (mirror broken?)"

KERNEL_ABI_PKG="$(echo "$KERNEL_DEPENDS" | tr ',' '\n' \
  | grep -oE 'linux-image-[0-9]+\.[0-9]+\.[0-9]+-[0-9]+-generic' \
  | head -1)"
[[ -n "$KERNEL_ABI_PKG" ]] || die "could not parse kernel ABI pkg from: $KERNEL_DEPENDS"

KERNEL_MODULES_PKG="${KERNEL_ABI_PKG/linux-image-/linux-modules-}"
log "kernel ABI pkg     = $KERNEL_ABI_PKG"
log "kernel modules pkg = $KERNEL_MODULES_PKG"

# ── 查询每个包的 tip 版本，写到 TSV ────────────────────────────────
TSV="$WORK/pins.tsv"
: >"$TSV"

resolve_and_record() {
  local category="$1" pkg="$2"
  local ver
  ver="$(candidate_version "$pkg")"
  [[ -n "$ver" && "$ver" != "(none)" ]] || die "no candidate for $pkg in $SUITE/$ARCH"
  printf '%s\t%s\t%s\n' "$category" "$pkg" "$ver" >>"$TSV"
  log "  [$category] $pkg = $ver"
}

log "resolving tip versions"
for p in "${PIN_COMMON_NAMES[@]}";           do resolve_and_record common           "$p"; done
resolve_and_record common "$KERNEL_ABI_PKG"
resolve_and_record common "$KERNEL_MODULES_PKG"
for p in "${PIN_DESKTOP_NAMES[@]}";          do resolve_and_record desktop          "$p"; done
for p in "${PIN_SERVER_NAMES[@]}";           do resolve_and_record server           "$p"; done
for p in "${PIN_OPTIONAL_HEADERS_NAMES[@]}"; do resolve_and_record optional_headers "$p"; done

# ── 生成 package-pins.json ─────────────────────────────────────────
BUILD="$(date -u +%Y%m%d%H)"
# version 从旧 json 继承（产品版本线 0.1.0），无旧文件则从 0.1.0 起步
VERSION="0.1.0"
if [[ -f "$OUT_JSON" ]]; then
  OLD_VERSION="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$OUT_JSON" 2>/dev/null || echo "")"
  [[ -n "$OLD_VERSION" ]] && VERSION="$OLD_VERSION"
fi

NEW_JSON_TMP="$WORK/package-pins.json.new"
python3 - "$NEW_JSON_TMP" "$VERSION" "$BUILD" "$SUITE" "$ARCH" "$TSV" <<'PY'
import json, sys, collections

out_path, version, build, suite, arch, tsv_path = sys.argv[1:7]

buckets = collections.OrderedDict([
    ("common", []),
    ("desktop", []),
    ("server", []),
    ("optional_headers", []),
])
with open(tsv_path, encoding="utf-8") as f:
    for line in f:
        line = line.rstrip("\n")
        if not line:
            continue
        category, name, ver = line.split("\t")
        buckets[category].append({"name": name, "version": ver})

doc = {
    "schema": "agentos.base_security.pins/v1",
    "version": version,
    "build": int(build),
    "suite": suite,
    "arch_default": arch,
    "product": "agentos-base",
    "channel": "stable",
    "requires_reboot": True,
    "notes": f"v2.2 plan-B: pins auto-synced from {suite}-security/-updates tip by sync-pins-from-archive.sh",
    "usn_refs": ["auto-resolved at build time (no hand-maintained list)"],
    "packages": buckets,
    "apply": {
        "method": "offline_dpkg_pool",
        "forbid": ["unattended-upgrade", "update-manager", "apt full-upgrade without pins"],
        "keep_old_kernels": True,
    },
}
with open(out_path, "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2, ensure_ascii=False)
    f.write("\n")
PY

log "--- new package-pins.json ---"
cat "$NEW_JSON_TMP"
log "-----------------------------"

if [[ "$DRY_RUN" == "1" ]]; then
  log "dry-run: not replacing $OUT_JSON"
  exit 0
fi

mv "$NEW_JSON_TMP" "$OUT_JSON"
log "OK: wrote $OUT_JSON (version=$VERSION build=$BUILD suite=$SUITE arch=$ARCH)"
