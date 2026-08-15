# AgentOS X bake-time brand assets (Brand Pack v1.0)

Source of truth: monorepo `delivery/agentnet-brand-pack/`.

| Path | Use |
|------|-----|
| `desktop/*` | Desktop ISO wallpaper, GRUB splash, install banner (full mark) |
| `server/*` | Server ISO GRUB splash + install banner (**line art only**) |

ISO build scripts copy these into rootfs/ISO during bake. After changing assets, re-run bake on the Linux build host.
