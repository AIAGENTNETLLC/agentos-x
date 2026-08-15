# AgentOS X

Agent-native operating system (Linux kernel + GNOME / AgentOS session).

The desktop runs the built-in AgentX operator (settings via control-center, messaging via the preinstalled IM client). Natural language can drive files, system tasks, networking, and the office suite.

This repository is self-contained: runtime crates, image build scripts, in-tree `AgentOS-Sources/`, and vendored shared libraries.

## Layout

- `crates/` `apps/` — runtime, office modules, CLI, API
- `AgentOS-Sources/` — language packs, system UI components, installers
- `vendor/` — vendored kernel/agent/contracts and desktop stack
- `deploy/desktop-image/` — Desktop ISO (`build-desktop-iso.sh`) and installer
- `deploy/server-image/` — Server ISO
- `docs/` — user guides, install/troubleshooting, AHCP protocol

## Build

```bash
cargo build --release --bin agentx
```

Image builds require Linux. Set `WORK_DIR` / `ISO_OUT` / `AGENTOS_SOURCES` as needed:

```bash
bash deploy/gates/preflight-desktop-iso-bake.sh
bash deploy/desktop-image/build-desktop-iso.sh /path/to/agentos-x-desktop.iso
```

Official install images are published on the downloads CDN, not as GitHub Release assets.

## License

See `LICENSE`.
