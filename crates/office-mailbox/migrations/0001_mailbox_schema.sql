-- AgentOS X 办公套件 · 邮箱申请（mailbox）· mailbox schema（单机单租户·内置 PG）。
-- 照 office-customerservice 范式：组织号退化为 InstanceContext 实例级常量
--   （TEXT 列保留便于审计·不做跨 schema FK）。
-- 独立 mailbox schema·按本 crate 独立编号·首启幂等自建（与 store 的 ensure_schema 一致）。
-- 前缀 4 位统一（sqlx 铁律）。
--
-- 按新模型重裁（EOS 退役·邮件语义归 MAIL）：申请单 + 审批走 office；真 provision 调 MAIL。
-- 🔴 真 provision 调 MAIL 留 TODO（待 codex-mail 确认 provision 端点）：approve 置 status=approved·
--    不假接 MAIL；mail_account_ref / provisioned_at 由 provision 回调回填（mark_provisioned 预留）。
-- 1 表：mailbox_request（状态机 pending→approved→provisioned/rejected·provisioned/rejected 终态）。

CREATE SCHEMA IF NOT EXISTS mailbox;

-- 邮箱申请单（状态机 pending→approved→provisioned·pending/approved→rejected·后两态终态）。
CREATE TABLE IF NOT EXISTS mailbox.mailbox_request (
    request_id             TEXT PRIMARY KEY,
    organization_id        TEXT NOT NULL,
    requester_principal_id TEXT NOT NULL,              -- person:uuid / agent:uuid（人和 agent 平等）
    desired_address        TEXT NOT NULL,              -- 期望邮箱地址
    purpose                TEXT,                       -- 用途说明·可空
    status                 TEXT NOT NULL DEFAULT 'pending', -- pending / approved / provisioned / rejected
    approved_by            TEXT,                       -- 审批 / 驳回处理人·可空
    provisioned_at         TIMESTAMPTZ,                -- provision 完成时间·可空（MAIL 返回后填）
    mail_account_ref       TEXT,                       -- 🔴 MAIL 返的账号引用·可空（provision 后回填·当前留 TODO 不假接）
    created_at             TIMESTAMPTZ NOT NULL,
    updated_at             TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_mailbox_request_status
    ON mailbox.mailbox_request (organization_id, status, created_at DESC);
