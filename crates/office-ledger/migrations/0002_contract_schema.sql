-- AgentOS X 办公套件 · 合同登记（A-9）· 复用 fapiao schema（与票据同库·便于关联发票/订单）。
-- 合同元数据表 + 合同↔发票/订单 关联表。DocuSeal 签署后置（本批次只登记元数据·签署链接字段预留）。
-- 前缀位数 4 位统一（sqlx 铁律·续 office-ledger 0001 编号）。

-- 合同登记表：一份合同一行。单租户·organization_id 来自 InstanceContext 实例级常量。
CREATE TABLE IF NOT EXISTS fapiao.contracts (
    contract_id           TEXT PRIMARY KEY,
    organization_id       TEXT NOT NULL,
    -- 合同编号（业务编号·组织内唯一）。
    contract_no           TEXT,
    -- 合同标题 / 名称。
    title                 TEXT NOT NULL,
    -- 合同方向：sales（销售·我方为卖方）/ purchase（采购·我方为买方）/ other。
    direction             TEXT NOT NULL DEFAULT 'other',
    -- 对方主体名称 / 税号。
    counterparty_name     TEXT NOT NULL,
    counterparty_tax_no   TEXT,
    -- 合同状态机：draft → pending_sign → active →（completed / terminated）。
    status                TEXT NOT NULL DEFAULT 'draft',
    -- 合同金额（含税·NUMERIC 防浮点）。
    amount                NUMERIC(18,2) NOT NULL DEFAULT 0,
    currency              TEXT NOT NULL DEFAULT 'CNY',
    -- 合同生效 / 截止日期。
    effective_date        DATE,
    expiry_date           DATE,
    -- DocuSeal 签署后置：签署文档引用 / 完成时间（本批次预留·NULL）。
    docuseal_ref          TEXT,
    signed_at             TIMESTAMPTZ,
    remark                TEXT,
    metadata              JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at            TIMESTAMPTZ NOT NULL,
    updated_at            TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_fapiao_contracts_org
    ON fapiao.contracts(organization_id);
CREATE INDEX IF NOT EXISTS idx_fapiao_contracts_status
    ON fapiao.contracts(status);
-- 合同编号在组织内唯一（NULL 不约束·草稿可无编号）。
CREATE UNIQUE INDEX IF NOT EXISTS uq_fapiao_contracts_no
    ON fapiao.contracts(organization_id, contract_no)
    WHERE contract_no IS NOT NULL;

-- 合同关联表：把合同关联到发票 / 订单（一份合同可关联多张发票 / 多笔订单）。
-- ref_kind = invoice → ref_id 是 fapiao.invoices.invoice_id；ref_kind = order → ref_id 是外部订单号。
CREATE TABLE IF NOT EXISTS fapiao.contract_links (
    link_id               TEXT PRIMARY KEY,
    contract_id           TEXT NOT NULL REFERENCES fapiao.contracts(contract_id) ON DELETE CASCADE,
    organization_id       TEXT NOT NULL,
    -- 关联类型：invoice（发票）/ order（订单）。
    ref_kind              TEXT NOT NULL,
    -- 被关联对象 id（发票 invoice_id 或订单号）。
    ref_id                TEXT NOT NULL,
    note                  TEXT,
    created_at            TIMESTAMPTZ NOT NULL,
    UNIQUE (contract_id, ref_kind, ref_id)
);

CREATE INDEX IF NOT EXISTS idx_fapiao_contract_links_contract
    ON fapiao.contract_links(contract_id);
CREATE INDEX IF NOT EXISTS idx_fapiao_contract_links_ref
    ON fapiao.contract_links(ref_kind, ref_id);
