# AgentOS Sources · catalog

**Baseline:** Ubuntu 24.04 LTS · GNOME 46  
**System (service+UI):** signed OTA · **Software:** AGPK-MARKET  
**Release UI:** settings-shell + system-update-entry (v2.2)  
**System update:** `deploy/ota/system-update-entry/` → `agentos-system-update` + UpdateManager D-Bus  
**Retired:** `settings-panel-system-ota` (do not reintroduce)

## System UI

| package_id | version | dir |
|---|---|---|
| `org.agentnet.agentos-x.ui.app-entry-kit` | **0.4.2** | `app-entry-kit` |
| `org.agentnet.agentos-x.ui.applications-browser` | **0.2.0** | `applications-browser` |
| `org.agentnet.agentos-x.ui.dock-agentos` | **0.4.0** | `dock-agentos` |
| `org.agentnet.agentos-x.ui.icon-kit` | **0.2.0** | `icon-kit` |
| `org.agentnet.agentos-x.ui.software-manager` | **0.2.0** | `software-manager` |
| `org.agentnet.agentos-x.ui.files-nautilus` | **0.3.0** | `files-nautilus` |
| `org.agentnet.agentos-x.ui.settings-shell` | **0.3.2** | `settings-shell` |
| `org.agentnet.agentos-x.ui.shell-chrome-gnome` | **0.5.5** | `shell-chrome-gnome` |
| `org.agentnet.agentos-x.ui.terminal-gnome` | **0.3.0** | `terminal-gnome` |
| `org.agentnet.agentos-x.ui.theme-yaru-agentos` | **0.4.0** | `theme-yaru-agentos` |
| `org.agentnet.agentos-x.ui.wallpaper-agentos` | **0.5.0** | `wallpaper-agentos` |
| `org.agentnet.agentos-x.ui.window-chrome-gtk` | **0.3.1** | `window-chrome-gtk` |

## Language

| package_id | version | dir |
|---|---|---|
| `org.agentnet.agentos-x.lang.zh-CN` | **0.2.0** | `lang-zh-CN` |

## Dev / base components

`ubuntu-noble-base-tools` · `ubuntu-noble-build-essential` · `rust-dev-meta` · `node-python-dev-meta`

## Install

```bash
sudo bash scripts/install-all-ui.sh
cd lang/lang-zh-CN && sudo ./install.sh
```

Evidence: `docs/dev-loop/HOST_SMOKE_EVIDENCE_2026-07-18.md`
