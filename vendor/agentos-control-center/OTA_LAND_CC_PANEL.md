# CC 面板合入

`overlay/panels/agentos/cc-agentos-panel.c` 的 suggested-action 逻辑变更后：

- **必须**重编并装入 control-center L1 payload / 烤盘 CC 步骤
- 仅 AgentOS-Sources OTA **不会**更新该按钮行为

发版 commit body 写：CC L1 rebuild=yes · pin this tip。
