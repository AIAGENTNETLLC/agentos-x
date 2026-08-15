# AgentOS X · sources and image layers

| Role | Path in this repo |
|------|-------------------|
| AgentOS X (including UI sources) | repository root |
| Desktop UI sources | `AgentOS-Sources/` |
| Desktop base | `deploy/desktop-image/desktop-base/` |
| Server base | `deploy/server-image/server-base/` |
| Base security | `deploy/base-security/` |
| Shell stack | `vendor/agentos-shell-stack/` · `vendor/agentos-mutter/` · `vendor/agentos-gnome-shell/` |
| Control center | `vendor/agentos-control-center/` · `deploy/ota/control-center-install.sh` |
| Update pack | `deploy/ota/build_runtime_ui_ota.sh` |
| Gates | `deploy/gates/preflight-desktop-iso-bake.sh` |

`AGENTOS_SOURCES` should point at `AgentOS-Sources/` in this tree (or a checkout of the same path). Version pins live in `deploy/VERSION_MAP.md`.
