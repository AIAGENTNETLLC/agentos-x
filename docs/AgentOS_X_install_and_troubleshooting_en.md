# AgentOS X — Install & Troubleshooting

> Public free ISOs: `https://downloads.aiagentnet.cloud/agentos-x/agentos-x-{desktop,server}.iso`  
> Deploy docs: `https://docs.aiagentnet.cloud/downloads` · Marketing: `https://www.aiagentnet.cloud/downloads`

| Edition | File | Where |
|---|---|---|
| **Desktop** | `agentos-x-desktop.iso` | Personal PC / workstation |
| **Server** | `agentos-x-server.iso` | Server / headless / cloud VM |

**Installer ISO** (not a cloud “system disk image”). Boot via **USB** or **on-disk boot tools** (e.g. Ventoy on Windows/Linux — no extra USB required). Security AGPKs (ClamAV / Lynis / fail2ban / host-probe) are **not** preinstalled.

### Download & verify

```bash
curl -fLO https://downloads.aiagentnet.cloud/agentos-x/agentos-x-desktop.iso
curl -fLO https://downloads.aiagentnet.cloud/agentos-x/agentos-x-desktop.iso.sha256
shasum -a 256 -c agentos-x-desktop.iso.sha256
```

### Boot installer

- **Disk boot:** download ISO → Ventoy (or GRUB loopback) → select ISO → Install to **target** disk.  
- **USB:** Etcher / Rufus / `dd`. UEFI; disable Secure Boot if needed.

### First LLM config (bring your own)

Settings or Web console (`ssh -L 18086:127.0.0.1:18086`) → protocol / Base URL / model / **your** API key → `/opt/agentx/llm.json`. Platform signup optional.

Full troubleshooting: docs `/downloads#iso-troubleshoot`.
