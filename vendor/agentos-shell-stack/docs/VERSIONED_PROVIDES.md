# Versioned Provides · 为什么 + 怎么写

## 问题

`gdm3` / `ubuntu-session` 的依赖是**带版本**的，例如：

```text
Depends: gnome-shell (>= 3.37.90)
```

若 `agentos-gnome-shell` 只写：

```text
Provides: gnome-shell
```

（**无版本**）→ apt **不**认为满足 `>= 3.37.90` → 装 gdm3 失败或强行装回 Ubuntu `gnome-shell`。

## 正确写法（Debian Policy）

在 **同一包** 的 `control` 里，`Provides` 用 **带版本** 声明：

```text
Provides: gnome-shell (= 46.0-0ubuntu6~24.04.14+agentos.3), gnome-shell-common (= 46.0-0ubuntu6~24.04.14+agentos.3)
```

语法：`虚拟包名 (= 具体版本)`  
版本应 **≥** 依赖约束（`>= 3.37.90`），通常用本包 `Version:` 字段同值。

mutter 同理（如有版本依赖）：

```text
Provides: mutter (= 46.2-1ubuntu0.24.04.16+agentos.3), libmutter-14-0 (= 46.2-1ubuntu0.24.04.16+agentos.3), …
```

## 流程（强制）

1. **本机 monorepo / agentos-x 源码**改 `pack-agentos-shell-stack.sh` / `debian/control`  
2. 推仓 / rsync 到build host  
3. **on the build host** `bash pack-agentos-shell-stack.sh`（或仅 repack 已有 destdir）打 `+agentos.3`  
4. live build host/guest：`install-agentos-shell-stack.sh` 测  
5. **回退**基线  

禁止：只在on the build host手改 control 不回写源码仓。

## 实现位置

| 文件 | 作用 |
|------|------|
| `scripts/pack-agentos-shell-stack.sh` | `versioned_provides()` 生成 Provides |
| `vendor/agentos-*/debian/control` | 文档模板（fat deb 以 pack 脚本为准） |
