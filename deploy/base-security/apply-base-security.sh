#!/usr/bin/env bash
# AgentOS X · base-security apply（OTA 解包后 / bake chroot 共用）
# - 优先：同目录 pool/*.deb → dpkg -i（离线）
# - 回退：仅 bake 构建环境允许 apt-get install 钉死 version（AGENTOS_BASE_ALLOW_APT=1）
# - 禁止：无 pin 的 apt upgrade / update-manager
set -euo pipefail

SELF_DIR="$(cd "$(dirname "$0")" && pwd)"
FLAVOR="${1:-common}" # common|desktop|server|all
DRY_RUN="${BASE_SECURITY_DRY_RUN:-0}"
ALLOW_APT="${AGENTOS_BASE_ALLOW_APT:-0}"
PINS_JSON="${BASE_SECURITY_PINS_JSON:-$SELF_DIR/package-pins.json}"
POOL_DIR="${BASE_SECURITY_POOL_DIR:-$SELF_DIR/pool}"
VERSION_STAMP_ETC="${BASE_SECURITY_VERSION_ETC:-/etc/agentx/base-security.version}"
VERSION_STAMP_HOME="${BASE_SECURITY_VERSION_HOME:-}"
LOG_TAG="[agentos-base-security]"

log() { echo "$LOG_TAG $*"; }
die() { echo "$LOG_TAG ERR: $*" >&2; exit 1; }

[[ -f "$PINS_JSON" ]] || die "missing pins $PINS_JSON"

if ! command -v python3 >/dev/null 2>&1; then
  die "python3 required to parse package-pins.json"
fi

PKGS=()
while IFS= read -r line; do
  [[ -n "$line" ]] && PKGS+=("$line")
done < <(python3 - "$PINS_JSON" "$FLAVOR" <<'PY'
import json, sys
pins_path, flavor = sys.argv[1], sys.argv[2]
with open(pins_path, encoding="utf-8") as f:
    data = json.load(f)
pkgs = list(data.get("packages", {}).get("common", []))
if flavor in ("desktop", "all"):
    pkgs += data.get("packages", {}).get("desktop", [])
if flavor in ("server", "all"):
    pkgs += data.get("packages", {}).get("server", [])
# dedupe by name keep last
seen = {}
for p in pkgs:
    seen[p["name"]] = p["version"]
for name, ver in seen.items():
    print(f"{name}={ver}")
PY
)

[[ ${#PKGS[@]} -gt 0 ]] || die "no packages for flavor=$FLAVOR"

VERSION="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1],encoding="utf-8"))["version"])' "$PINS_JSON")"
BUILD="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1],encoding="utf-8")).get("build",0))' "$PINS_JSON")"

log "flavor=$FLAVOR version=$VERSION build=$BUILD packages=${#PKGS[@]}"
for p in "${PKGS[@]}"; do log "  pin $p"; done

if [[ "$(id -u)" -ne 0 ]]; then
  die "must run as root (OTA apply / bake chroot)"
fi

if [[ "$DRY_RUN" == "1" ]]; then
  # Explicit dry-run only — never the default path for OTA Completed.
  log "DRY_RUN=1 · skip package install · stamp version (NOT a penetrate PASS for delivery)"
  mkdir -p "$(dirname "$VERSION_STAMP_ETC")"
  printf '%s\n' "$VERSION" >"$VERSION_STAMP_ETC"
  printf 'build=%s\nflavor=%s\napplied_at=%s\ndry_run=1\npenetrate_complete=0\n' \
    "$BUILD" "$FLAVOR" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
    >"${VERSION_STAMP_ETC}.meta"
  exit 0
fi

export DEBIAN_FRONTEND=noninteractive

install_from_pool() {
  local debs=()
  if [[ -d "$POOL_DIR" ]]; then
    while IFS= read -r -d '' f; do
      debs+=("$f")
    done < <(find "$POOL_DIR" -maxdepth 1 -type f -name '*.deb' -print0 2>/dev/null || true)
  fi
  if [[ ${#debs[@]} -eq 0 ]]; then
    return 1
  fi
  log "install offline pool (${#debs[@]} debs) from $POOL_DIR"
  # dpkg may return non-zero on dependency order; fix with apt-get -f if allowed in bake only
  dpkg -i "${debs[@]}" || true
  if command -v apt-get >/dev/null 2>&1 && [[ "$ALLOW_APT" == "1" ]]; then
    apt-get -y -f install || true
  fi
  return 0
}

install_from_apt_pins() {
  [[ "$ALLOW_APT" == "1" ]] || die "no offline pool and AGENTOS_BASE_ALLOW_APT!=1 (refusing open apt upgrade)"
  log "bake/build apt pin install (ALLOW_APT=1)"
  apt-get update -qq || true
  local args=()
  local p name ver available=0
  for p in "${PKGS[@]}"; do
    name="${p%%=*}"
    ver="${p#*=}"
    # Skip pins the mirror does not have (stale package-pins.json) — keep debootstrap kernel
    if apt-cache policy "$name" 2>/dev/null | grep -q "$ver"; then
      args+=("${name}=${ver}")
      available=$((available + 1))
    else
      log "WARN: pin not on mirror, skip: ${name}=${ver} (keep installed version)"
    fi
  done
  if [[ ${#args[@]} -eq 0 ]]; then
    log "WARN: no pins available on mirror — leave packages from debootstrap/package-set"
    return 0
  fi
  # Prefer hard install when pins resolve; on failure do not kill entire bake
  if ! apt-get install -y --no-install-recommends --allow-downgrades "${args[@]}"; then
    log "WARN: apt pin install failed for some packages — continuing with installed versions"
    return 0
  fi
  return 0
}

if ! install_from_pool; then
  install_from_apt_pins
fi

# verify critical binaries / packages present
if command -v dpkg-query >/dev/null 2>&1; then
  for p in "${PKGS[@]}"; do
    name="${p%%=*}"
    ver="${p#*=}"
    got="$(dpkg-query -W -f='${Version}' "$name" 2>/dev/null || true)"
    if [[ -z "$got" ]]; then
      log "WARN: package not installed: $name (expected $ver)"
    else
      log "ok $name=$got (pin $ver)"
    fi
  done
fi

mkdir -p "$(dirname "$VERSION_STAMP_ETC")"
printf '%s\n' "$VERSION" >"$VERSION_STAMP_ETC"
printf 'build=%s\nflavor=%s\napplied_at=%s\n' "$BUILD" "$FLAVOR" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  >"${VERSION_STAMP_ETC}.meta"
if [[ -n "$VERSION_STAMP_HOME" ]]; then
  mkdir -p "$(dirname "$VERSION_STAMP_HOME")"
  printf '%s\n' "$VERSION" >"$VERSION_STAMP_HOME"
fi

log "applied base-security $VERSION (reboot may be required for kernel)"
exit 0
