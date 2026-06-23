-- AgentOS X 办公套件 · 治理审计（governance）· governance schema（单机单租户·内置 PG）。
-- 照 office-customerservice / office-asset 范式：组织号退化为 InstanceContext 实例级常量
--   （TEXT 列保留便于审计·不做跨 schema FK）。
-- 独立 governance schema·按本 crate 独立编号·首启幂等自建（与 store 的 ensure_schema 一致）。
-- 前缀 4 位统一（sqlx 铁律）。
--
-- 按新模型重裁（EOS 退役）：device / deployment-fleet 砸；license 激活在 office gating（不在本域）。
-- 3 表：audit_event（审计·只追加）
--   / compliance_record（合规·状态机 open→reviewing→passed/failed·reviewing→open 退回重审）
--   / governance_policy（治理策略·key→value JSONB·(org,key) 唯一·upsert last-write-wins）。

CREATE SCHEMA IF NOT EXISTS governance;

-- 审计事件（只追加·不改）。
CREATE TABLE IF NOT EXISTS governance.audit_event (
    audit_id            TEXT PRIMARY KEY,
    organization_id     TEXT NOT NULL,
    actor_principal_id  TEXT NOT NULL,                  -- person:uuid / agent:uuid（人和 agent 平等）
    action              TEXT NOT NULL,                  -- 如 approval.submit / member.add
    resource_type       TEXT,                           -- 可空·如 ticket / member
    resource_id         TEXT,                           -- 可空
    detail              JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at          TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_governance_audit_actor
    ON governance.audit_event (organization_id, actor_principal_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_governance_audit_action
    ON governance.audit_event (organization_id, action, created_at DESC);

-- 合规检查记录（状态机 open→reviewing→passed/failed·reviewing→open 退回重审·passed/failed 终态）。
CREATE TABLE IF NOT EXISTS governance.compliance_record (
    record_id        TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL,
    category         TEXT NOT NULL,                     -- 如 data_retention / access_review
    status           TEXT NOT NULL DEFAULT 'open',      -- open / reviewing / passed / failed
    detail           JSONB NOT NULL DEFAULT '{}'::jsonb,
    reviewed_by      TEXT,                              -- person:uuid / agent:uuid·终审填
    created_at       TIMESTAMPTZ NOT NULL,
    updated_at       TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_governance_compliance_status
    ON governance.compliance_record (organization_id, status, created_at DESC);

-- 治理策略（key→value JSONB·(org,key) 唯一·upsert last-write-wins）。
CREATE TABLE IF NOT EXISTS governance.governance_policy (
    policy_id        TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL,
    key              TEXT NOT NULL,
    value            JSONB NOT NULL DEFAULT '{}'::jsonb,
    updated_by       TEXT,                              -- person:uuid / agent:uuid
    updated_at       TIMESTAMPTZ NOT NULL,
    UNIQUE (organization_id, key)
);
