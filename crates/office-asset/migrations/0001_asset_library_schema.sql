-- AgentOS X 办公套件 · 统一资产库（asset_library）· asset_library schema（单机单租户·内置 PG）。
-- 照 office-recruiting 范式：组织号退化为 InstanceContext 实例级常量（TEXT 列保留便于审计·不做跨 schema FK）。
-- 独立 asset_library schema·按本 crate 独立编号·首启幂等自建（与 store 的 ensure_schema 一致）。
-- 前缀 4 位统一（sqlx 铁律）。
--
-- 单表 asset：登记公司资产（文件 / 设备 / 许可证 / 凭证引用等）·状态机 active→retired。
-- ref_uri 软指向被登记资源（文件 / 凭证·含 office-docs doc_ref）·不持有其生命周期。
-- owner_principal_id 软关联（person:uuid / agent:uuid·人和 agent 平等·可空）。

CREATE SCHEMA IF NOT EXISTS asset_library;

CREATE TABLE IF NOT EXISTS asset_library.asset (
    asset_id          TEXT PRIMARY KEY,
    organization_id   TEXT NOT NULL,
    name              TEXT NOT NULL,
    asset_type        TEXT NOT NULL DEFAULT 'other',   -- file / device / license / credential_ref / other
    ref_uri           TEXT,                            -- 软指向文件 / 凭证（含 office-docs doc_ref）·可空
    owner_principal_id TEXT,                           -- 软关联 principal·可空（person:uuid / agent:uuid）
    status            TEXT NOT NULL DEFAULT 'active',  -- active / retired
    tags              JSONB NOT NULL DEFAULT '[]'::jsonb,
    metadata          JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at        TIMESTAMPTZ NOT NULL,
    updated_at        TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_asset_library_asset_org
    ON asset_library.asset (organization_id, status, asset_type, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_asset_library_asset_owner
    ON asset_library.asset (organization_id, owner_principal_id);
