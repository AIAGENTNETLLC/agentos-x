#!/usr/bin/env bash
# 构建 agentos-base OTA 制品（tar.gz）：META + pins + apply + 可选离线 deb pool
# 在宇数据盘执行；本机可 --skip-debs 只打结构包做 dry-run。
# 不上传 CDN、不签发、不改现机。
#
# 方案 B：默认在打 tar 前先跑 sync-pins-from-archive.sh，把 package-pins.json
# 与 noble tip 对齐。CI 重现 / 紧急回滚场景传 --frozen 跳过 sync。
set -euo pipefail

SELF_DIR="$(cd "$(dirname "$0")" && pwd)"

OUT="${OUT:-}"
SKIP_DEBS=0
FROZEN=0
FLAVOR_POOL="${FLAVOR_POOL:-all}" # all|desktop|server|common
ARCH="${BASE_SECURITY_ARCH:-amd64}"
MIRROR="${AGENTOS_BASE_APT_MIRROR:-https://mirrors.tuna.tsinghua.edu.cn/ubuntu}"
SUITE="${BASE_SECURITY_SUITE:-noble}"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --out) OUT="$2"; shift 2 ;;
    --skip-debs) SKIP_DEBS=1; shift ;;
    --frozen) FROZEN=1; shift ;;
    --flavor) FLAVOR_POOL="$2"; shift 2 ;;
    --arch) ARCH="$2"; shift 2 ;;
    --mirror) MIRROR="$2"; shift 2 ;;
    -h|--help)
      echo "usage: $0 --out /path/agentos-base-VERSION.tar.gz [--skip-debs] [--frozen] [--flavor all|desktop|server|common]"
      exit 0
      ;;
    *) echo "unknown arg: $1" >&2; exit 2 ;;
  esac
done

# 方案 B：先 sync 到 noble tip（除非显式 --frozen）
if [[ "$FROZEN" == "1" ]]; then
  echo "[build] --frozen · skip sync-pins-from-archive (use existing package-pins.json)"
else
  echo "[build] sync pins from $SUITE tip (arch=$ARCH mirror=$MIRROR)"
  BASE_SECURITY_SUITE="$SUITE" \
  BASE_SECURITY_ARCH="$ARCH" \
  AGENTOS_BASE_APT_MIRROR="$MIRROR" \
    bash "$SELF_DIR/sync-pins-from-archive.sh"
fi

# version/build 从刚同步好的 package-pins.json 读
VERSION="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$SELF_DIR/package-pins.json")"
BUILD="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["build"])'    "$SELF_DIR/package-pins.json")"
if [[ -z "$OUT" ]]; then
  OUT="$(pwd)/agentos-base-${VERSION}.tar.gz"
fi

STAGE="$(mktemp -d "${TMPDIR:-/tmp}/agentos-base-ota.XXXXXX")"
cleanup() { rm -rf "$STAGE"; }
trap cleanup EXIT

mkdir -p "$STAGE/base/pool" "$STAGE/bin"

cp -a "$SELF_DIR/package-pins.json" "$STAGE/base/package-pins.json"
cp -a "$SELF_DIR/apply-base-security.sh" "$STAGE/base/apply.sh"
chmod 755 "$STAGE/base/apply.sh"

# META
python3 - "$STAGE/META.json" "$VERSION" "$BUILD" "$FLAVOR_POOL" <<'PY'
import json, sys, datetime
path, version, build, flavor = sys.argv[1:5]
meta = {
  "kind": "base-security",
  "product": "agentos-base",
  "version": version,
  "build": int(build),
  "flavor": flavor,
  "requires_reboot": True,
  "created_at": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
  "apply": "base/apply.sh",
  "pins": "base/package-pins.json",
}
with open(path, "w", encoding="utf-8") as f:
    json.dump(meta, f, indent=2, ensure_ascii=False)
    f.write("\n")
PY

download_debs() {
  command -v apt-get >/dev/null 2>&1 || {
    echo "[WARN] no apt-get · skip deb download (use --skip-debs on non-Debian builders)" >&2
    return 0
  }
  local list=()
  while IFS= read -r line; do
    [[ -n "$line" ]] && list+=("$line")
  done < <(python3 - "$SELF_DIR/package-pins.json" "$FLAVOR_POOL" <<'PY'
import json, sys
path, flavor = sys.argv[1], sys.argv[2]
data = json.load(open(path, encoding="utf-8"))
pkgs = list(data["packages"]["common"])
if flavor in ("desktop", "all"):
    pkgs += data["packages"].get("desktop", [])
if flavor in ("server", "all"):
    pkgs += data["packages"].get("server", [])
seen = {}
for p in pkgs:
    seen[p["name"]] = p["version"]
for n, v in seen.items():
    print(f"{n}={v}")
PY
  )
  local work="$STAGE/apt-work"
  mkdir -p "$work/etc/apt/apt.conf.d" "$work/var/lib/apt/lists" "$work/var/cache/apt/archives" \
    "$work/etc/apt/preferences.d"
  # minimal sources for download-only
  cat >"$work/etc/apt/sources.list" <<EOF
deb [arch=${ARCH}] ${MIRROR} ${SUITE} main universe
deb [arch=${ARCH}] ${MIRROR} ${SUITE}-security main universe
deb [arch=${ARCH}] ${MIRROR} ${SUITE}-updates main universe
EOF
  printf 'Dir "%s";\n' "$work" >"$work/etc/apt/apt.conf.d/00root"
  echo "Acquire::Languages \"none\";" >"$work/etc/apt/apt.conf.d/99lang"
  APT_CONFIG="$work/etc/apt/apt.conf.d/00root"
  # Note: full offline apt root is fragile; prefer `apt-get download` on a real Ubuntu host.
  if ! apt-get -o Dir::Etc::sourcelist="$work/etc/apt/sources.list" \
      -o Dir::Etc::sourceparts=/dev/null \
      -o Dir::Cache::archives="$STAGE/base/pool" \
      -o APT::Architecture="$ARCH" \
      update 2>/dev/null; then
    echo "[WARN] apt-get update failed in sandbox · try host apt-get download" >&2
  fi
  (
    cd "$STAGE/base/pool"
    for p in "${list[@]}"; do
      name="${p%%=*}"
      ver="${p#*=}"
      echo "[pool] download ${name}=${ver}"
      apt-get download "${name}=${ver}" 2>/dev/null \
        || apt-get download "$name" 2>/dev/null \
        || echo "[WARN] could not download $p" >&2
    done
  )
  # also try modules/image companion if only meta downloaded
  ls -la "$STAGE/base/pool" || true
}

if [[ "$SKIP_DEBS" == "1" ]]; then
  echo "[build] skip deb pool (--skip-debs)"
  echo "# empty pool — apply requires AGENTOS_BASE_ALLOW_APT=1 or rebuild with debs" \
    >"$STAGE/base/pool/README.txt"
else
  download_debs
fi

mkdir -p "$(dirname "$OUT")"
tar -C "$STAGE" -czf "$OUT" META.json base bin
echo "STAGED_ARTIFACT $OUT"
sha256sum "$OUT" 2>/dev/null || shasum -a 256 "$OUT"
python3 -c 'import json; print(json.load(open("'"$STAGE"'/META.json")))'
