# How to install an AgentOS Sources component

Sources ship in this repository under `AgentOS-Sources/`. There is no separate Sources git remote.

```bash
cd AgentOS-Sources
sudo bash scripts/install-all-ui.sh
# then in a user session
agentos-apply-system-ui
```

To install one component, run that component's `install.sh` after verifying the tree you built from.

System ISO and signed updates are published on the downloads CDN, not as this directory's GitHub Releases.
