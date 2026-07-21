# 品牌与系统材料（Sources 侧指针）

| 字段 | 值 |
|------|-----|
| 品牌真源 | monorepo **`brand/`**（不在本仓） |
| 系统材料包 | monorepo **`brand/AGENTOS_SYSTEM_MATERIALS.md`** |
| 无底 Logo | monorepo `brand/derived/transparent/` |
| 烤盘 greeter | `AgentOS X/agentos-x/.../desktop-base/src/brand/` + `apply-login-brand.sh` |

## 纪律

1. UI 文案用 **AgentOS / AgentNet** 口径，不写他牌产品名作对标。  
2. 需要 logo 时依赖 **无底** `mark-clear-*`，禁止炭黑方底贴登录/叠层。  
3. 改 UI 组件在本仓 `components/ui/*`；改 GDM/烤盘品牌在 **agentos-x**，不在本仓假改。

再生 logo：

```bash
cd /Users/kentlee/project
python3 brand/scripts/export_transparent_marks.py
```
