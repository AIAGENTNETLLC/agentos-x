-- AgentOS X 办公套件 · 客服（customerservice）· customerservice schema（单机单租户·内置 PG）。
-- 照 office-recruiting 范式：组织号退化为 InstanceContext 实例级常量（TEXT 列保留便于审计·不做跨 schema FK）。
-- 独立 customerservice schema·按本 crate 独立编号·首启幂等自建（与各 store 的 ensure_schema 一致）。
-- 前缀 4 位统一（sqlx 铁律）。
--
-- 4 表：ticket（工单·状态机 new→open→pending→resolved→closed·resolved→open 可重开·closed 终态）
--   / ticket_message（工单消息·inbound/outbound·manual 全链落此·IM 投递待 M5）
--   / customer（客户档案·im_principal_id 软关联·人和 agent 平等）
--   / csat（满意度·1-5 分）。
-- customer_id 软关联（可空·无 FK）；知识库复用 office-docs（不在本 schema）。

CREATE SCHEMA IF NOT EXISTS customerservice;

-- 客户档案。
CREATE TABLE IF NOT EXISTS customerservice.customer (
    customer_id      TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL,
    display_name     TEXT NOT NULL,
    im_principal_id  TEXT,                            -- 软关联 IM principal·可空（person:uuid / agent:uuid）
    email            TEXT,
    phone            TEXT,
    tags             JSONB NOT NULL DEFAULT '[]'::jsonb,
    note             TEXT,
    created_at       TIMESTAMPTZ NOT NULL,
    updated_at       TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_customerservice_customer_org
    ON customerservice.customer (organization_id, created_at DESC);

-- 工单（状态机 new→open→pending→resolved→closed·resolved→open 重开·closed 终态）。
CREATE TABLE IF NOT EXISTS customerservice.ticket (
    ticket_id            TEXT PRIMARY KEY,
    organization_id      TEXT NOT NULL,
    customer_id          TEXT REFERENCES customerservice.customer(customer_id) ON DELETE SET NULL,
    channel              TEXT NOT NULL DEFAULT 'manual',  -- im / email / manual
    subject              TEXT NOT NULL,
    status               TEXT NOT NULL DEFAULT 'new',     -- new / open / pending / resolved / closed
    priority             TEXT NOT NULL DEFAULT 'normal',  -- low / normal / high / urgent
    assignee_principal_id TEXT,                           -- person:uuid / agent:uuid（人和 agent 平等）
    source_ref           TEXT,                            -- IM 会话地址·可空（M5 自动建单时填）
    sla_due_at           TIMESTAMPTZ,
    first_response_at    TIMESTAMPTZ,
    resolved_at          TIMESTAMPTZ,
    created_at           TIMESTAMPTZ NOT NULL,
    updated_at           TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_customerservice_ticket_status
    ON customerservice.ticket (organization_id, status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_customerservice_ticket_sla
    ON customerservice.ticket (organization_id, status, sla_due_at);

-- 工单消息（inbound/outbound·manual 全链落此·channel=im 时 IM 投递待 M5）。
CREATE TABLE IF NOT EXISTS customerservice.ticket_message (
    message_id          TEXT PRIMARY KEY,
    organization_id     TEXT NOT NULL,
    ticket_id           TEXT NOT NULL REFERENCES customerservice.ticket(ticket_id) ON DELETE CASCADE,
    author_principal_id TEXT NOT NULL,                   -- person:uuid / agent:uuid
    direction           TEXT NOT NULL,                   -- inbound / outbound
    body                TEXT NOT NULL,
    created_at          TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_customerservice_message_ticket
    ON customerservice.ticket_message (organization_id, ticket_id, created_at);

-- CSAT 满意度（1-5 分·关联工单）。
CREATE TABLE IF NOT EXISTS customerservice.csat (
    csat_id          TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL,
    ticket_id        TEXT NOT NULL REFERENCES customerservice.ticket(ticket_id) ON DELETE CASCADE,
    score            INTEGER NOT NULL,                   -- 1-5
    comment          TEXT,
    created_at       TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_customerservice_csat_ticket
    ON customerservice.csat (organization_id, ticket_id);
