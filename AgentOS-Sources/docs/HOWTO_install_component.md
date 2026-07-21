# How to install an AgentOS Sources component

1. Open https://宇 Forgejo `agentnet/AgentOS-Sources`/releases
2. Download `*.tar.gz` and matching `*.sha256`
3. `sha256sum -c *.sha256`
4. `tar -xzf … && cd … && sudo ./install.sh` (or `./install.sh` for user-level configs)

System ISO / OTA are **not** published here (R2 / CDN only).

## Install all UI meta components

```bash
cd ~/github-company/AgentOS-Sources
sudo bash scripts/install-all-ui.sh
# user session
agentos-apply-system-ui
```

Release tarballs: GitHub `Forgejo agentnet/AgentOS-Sources` tag `ui-meta-0.5.0`.
System update remains **signed OTA only** (`agentos-ota-check` / settings panel).
