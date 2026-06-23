-- AgentOS X 办公套件 · 组织成员（org）· org_directory schema（单机单租户·内置 PG）。
-- 照 office-asset / office-customerservice 范式：组织号退化为 InstanceContext 实例级常量
--   （TEXT 列保留便于审计·不做跨 schema FK）。
-- 独立 org_directory schema·按本 crate 独立编号·首启幂等自建（与 store 的 ensure_schema 一致）。
-- 前缀 4 位统一（sqlx 铁律）。
--
-- 按新模型重裁（EOS 退役·身份类归树根）：
--   agent-credentials / controlled-secrets = 身份类归树根 agent-identity（不在 office）；fleet 砸。
--   office 侧只留最小成员视图 = 组织成员名册（人和 agent 平等·不持 credentials）。
-- 1 表：org_member（成员目录·状态机 active→suspended→removed·(org,principal) 唯一）。

CREATE SCHEMA IF NOT EXISTS org_directory;

-- 组织成员（成员目录·不持 credentials·那归树根 agent-identity）。
CREATE TABLE IF NOT EXISTS org_directory.org_member (
    member_id        TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL,
    principal_id     TEXT NOT NULL,                     -- person:uuid / agent:uuid（人和 agent 平等）
    display_name     TEXT NOT NULL,
    member_type      TEXT NOT NULL DEFAULT 'human',     -- human / agent
    role             TEXT NOT NULL DEFAULT 'member',    -- 自由文本·如 admin / member
    status           TEXT NOT NULL DEFAULT 'active',    -- active / suspended / removed
    joined_at        TIMESTAMPTZ NOT NULL,
    created_at       TIMESTAMPTZ NOT NULL,
    updated_at       TIMESTAMPTZ NOT NULL,
    UNIQUE (organization_id, principal_id)
);
CREATE INDEX IF NOT EXISTS idx_org_member_status
    ON org_directory.org_member (organization_id, status, joined_at DESC);
