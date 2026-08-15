# ubuntu-noble-base-tools 0.1.0

AgentOS **component** meta-package: common Ubuntu 24.04 CLI tools.

## Install

```bash
sudo ./install.sh
```

Uses the machine's configured 外部包管理器 sources (recommend Aliyun/TUNA on the build host).  
Does **not** replace AgentOS OTA / system update.

## Files

| File | Purpose |
|------|---------|
| `packages.list` | 外部包管理器 package names |
| `install.sh` | noninteractive apt install |
| `AGPK_MANIFEST.json` | package identity |
