# CLAUDE.md — AgentOS X

Public operating-system repository. Contributor rules stay in `AGENTS.md`.

- Short compile checks are fine on a laptop. Release ISO builds belong on a Linux build host.
- `vendor/` is vendored. Mark local edits; do not silently rewrite upstream history.
- System upgrades for installed machines are signed AgentOS updates, not `apt upgrade`.
- ISO version numbers are set by the release owner, not invented in a bake script.
- Keep lab hostnames, LAN addresses, and private tokens out of this tree.
