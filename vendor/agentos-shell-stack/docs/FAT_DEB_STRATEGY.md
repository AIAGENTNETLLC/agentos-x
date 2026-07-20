# Fat deb strategy (L2-03)

| 选项 | 结论 |
|------|------|
| multi-binary 正规 debian (libmutter-14-0, mutter, …) | **延后** — meson 拆包与 symbols 成本高 |
| **fat deb + 完整 Conflicts/Replaces + versioned Provides** | **现行产品策略** |

`agentos-mutter` 单包覆盖 compositor + libs 文件面；`agentos-gnome-shell` 单包覆盖 shell + common。  
安装前 purge Ubuntu 同路径所有者；Provides 带版本满足 gdm3/session/extensions。
