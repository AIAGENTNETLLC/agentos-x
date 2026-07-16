# agentnet-im-app staging

This directory must contain the **full** IM Desktop binary `agentnet-im-app`.

- **Bake on Yu (Linux x86_64)**: build  
  `产品线/IM产品/代码/clients/linux-desktop` → `target/release/agentnet-im-app`  
  then either place here or pass `IM_DESKTOP_APP_BINARY=...` to `install-im-desktop.sh` / `build-desktop-iso.sh`.
- **Dev host (macOS)**: may hold a host-arch binary for structural packaging checks; **do not** ship macOS Mach-O into Linux ISO — rebuild on Yu.

`install-im-desktop.sh <rootfs>` is the single install entry used by Desktop ISO bake.
