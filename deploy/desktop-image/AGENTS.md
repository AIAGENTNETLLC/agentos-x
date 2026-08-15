# Desktop image build

Tip is the capability parent. Desktop ISO and signed updates are assembled from the same tip. Do not unpack an update tarball back onto an ISO rootfs.

| Item | Rule |
|------|------|
| ISO version | set by the release owner |
| Update version | independent semver for installed machines |
| Bake policy | `unset AGENTOS_OTA_PACKAGE` · `bake_policy=no_ota_tar_reapply` |
| Sources | in-tree `AgentOS-Sources/` |
| Data paths | override with `WORK_DIR`, `ISO_OUT`, `AGENTOS_SOURCES`, `AGENTOS_APT_CACHE_ROOT` |

## Scripts

| Script | Role |
|--------|------|
| `../gates/ensure-iso-bake-host-deps.sh` | host packages (mtools, xorriso, …) |
| `../gates/preflight-desktop-iso-bake.sh` | fail-closed checks before debootstrap |
| `build-desktop-iso.sh` | Desktop ISO |
| `install-to-disk.sh` | single-slot + recovery installer |
| `../ota/build_runtime_ui_ota.sh` | signed update package |

```bash
export AGENTOS_SOURCES="$(pwd)/../../AgentOS-Sources"
export WORK_DIR="${WORK_DIR:-$PWD/work/desktop}"
export ISO_OUT="${ISO_OUT:-$PWD/out/agentos-x-desktop.iso}"
unset AGENTOS_OTA_PACKAGE
bash ../gates/ensure-iso-bake-host-deps.sh
bash ../gates/preflight-desktop-iso-bake.sh
bash build-desktop-iso.sh "$ISO_OUT"
```

Do not `chown -R` a full rootfs: that clears setuid on `sudo`. Stop leftover QEMU guests after smoke tests.
