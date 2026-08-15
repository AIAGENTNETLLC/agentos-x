# AgentOS X · version map

| Field | Value |
|------|--------|
| Product version | set by the release owner (`git describe` / tag) |
| agentos-x SHA | `git rev-parse HEAD` (includes `AgentOS-Sources/`) |
| AgentOS-Sources | in-tree; no separate SHA |
| Shell package | `agentos-mutter` / `agentos-gnome-shell` from the shell-stack pool |
| Control-center payload | `/opt/agentos-control-center` |

Record the commit, shell deb filenames, and control-center payload hash on each public update. Do not invent a Sources-only commit hash.
