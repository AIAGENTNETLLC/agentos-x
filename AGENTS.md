# AgentOS X

This repository is the AgentOS X operating system tree: runtime, desktop/server image build, in-tree `AgentOS-Sources/`, and vendored libraries.

## Public docs

- `README.md` — overview and build
- `docs/AgentOS_X_user_guide_en.md` / `docs/AgentOS_X_使用指南.md`
- `docs/AgentOS_X_install_and_troubleshooting_en.md` / `docs/AgentOS_X_安装与故障排除.md`
- `docs/AGPK_user_guide.md`
- `docs/design/AHCP.md` — Agent-Human Capability Parity protocol

Do not add internal planning notes, release handoffs, host inventories, or private lab addresses to this tree.

## Build

```bash
cargo build --release --bin agentx
```

ISO bake is Linux-only. Run preflight, then the desktop or server image script. Override data-disk paths with `WORK_DIR`, `ISO_OUT`, and `AGENTOS_SOURCES`.

```bash
bash deploy/gates/preflight-desktop-iso-bake.sh
bash deploy/desktop-image/build-desktop-iso.sh /path/to/agentos-x-desktop.iso
```

## Checks

- `cargo test` for the crate you changed
- `bash deploy/gates/preflight-desktop-iso-bake.sh` before a long ISO build
- Do not treat unit tests or a green compile as a finished image

## Commits

Use a complete subject and body. Empty messages and one-word `fix` / `wip` subjects are not accepted.
