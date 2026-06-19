-- AgentOS X 办公套件 · 票据库（A-4）· fapiao schema（数电票结构化存内置 PG）。
-- 独立 schema·按本 crate 独立编号·不与 EOS 126 migration 混（施工方案 §4）。
-- 首启幂等自建（CREATE SCHEMA IF NOT EXISTS·空库出厂零数据）。
-- 前缀位数 4 位统一（sqlx 铁律·后续 migration 续 0002_… 保持位数）。

CREATE SCHEMA IF NOT EXISTS fapiao;

-- 发票头：一张数电票一行。单租户·organization_id 来自 InstanceContext 实例级常量。
CREATE TABLE IF NOT EXISTS fapiao.invoices (
    invoice_id            TEXT PRIMARY KEY,
    organization_id       TEXT NOT NULL,
    -- 票种：special（增值税专票）/ normal（普票·数电）/ electronic（全电发票）。
    invoice_kind          TEXT NOT NULL,
    -- 发票号码 / 代码（数电票为「发票号码」20 位·开具后回填）。
    invoice_number        TEXT,
    invoice_code          TEXT,
    -- 状态机：draft → issued → delivered →（red_reversed 红冲后）。也可 void 作废。
    status                TEXT NOT NULL DEFAULT 'draft',
    -- 购方（受票方）。
    buyer_name            TEXT NOT NULL,
    buyer_tax_no          TEXT,
    buyer_address_phone   TEXT,
    buyer_bank_account    TEXT,
    -- 销方（开票方·通常为本实例企业）。
    seller_name           TEXT NOT NULL,
    seller_tax_no         TEXT,
    seller_address_phone  TEXT,
    seller_bank_account   TEXT,
    -- 金额（不含税 / 税额 / 价税合计）。NUMERIC(18,2) 防浮点误差。
    amount_without_tax    NUMERIC(18,2) NOT NULL DEFAULT 0,
    tax_amount            NUMERIC(18,2) NOT NULL DEFAULT 0,
    total_amount          NUMERIC(18,2) NOT NULL DEFAULT 0,
    currency              TEXT NOT NULL DEFAULT 'CNY',
    -- 红冲关联：若本票是红冲票（负数），指向被红冲的原蓝票 invoice_id。
    red_reversal_of        TEXT REFERENCES fapiao.invoices(invoice_id) ON DELETE SET NULL,
    -- 红冲信息表编号（数电票红冲需先开红字信息确认单）。
    red_info_no            TEXT,
    remark                 TEXT,
    metadata               JSONB NOT NULL DEFAULT '{}'::jsonb,
    issued_at              TIMESTAMPTZ,
    created_at             TIMESTAMPTZ NOT NULL,
    updated_at             TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_fapiao_invoices_org
    ON fapiao.invoices(organization_id);
CREATE INDEX IF NOT EXISTS idx_fapiao_invoices_status
    ON fapiao.invoices(status);
CREATE INDEX IF NOT EXISTS idx_fapiao_invoices_red_of
    ON fapiao.invoices(red_reversal_of);
-- 发票号码在组织内唯一（NULL 不约束·草稿尚未取号）。
CREATE UNIQUE INDEX IF NOT EXISTS uq_fapiao_invoices_number
    ON fapiao.invoices(organization_id, invoice_number)
    WHERE invoice_number IS NOT NULL;

-- 发票明细行：一票多行（货物/服务）。
CREATE TABLE IF NOT EXISTS fapiao.invoice_lines (
    line_id               TEXT PRIMARY KEY,
    invoice_id            TEXT NOT NULL REFERENCES fapiao.invoices(invoice_id) ON DELETE CASCADE,
    -- 行序（同票内顺序）。
    line_no               INTEGER NOT NULL,
    -- 货物或应税劳务名称。
    item_name             TEXT NOT NULL,
    -- 税收分类编码（数电票必填·19 位）。
    tax_category_code     TEXT,
    specification         TEXT,
    unit                  TEXT,
    quantity              NUMERIC(18,6) NOT NULL DEFAULT 0,
    unit_price            NUMERIC(18,6) NOT NULL DEFAULT 0,
    -- 行不含税金额 / 税率 / 税额。
    amount_without_tax    NUMERIC(18,2) NOT NULL DEFAULT 0,
    tax_rate              NUMERIC(6,4) NOT NULL DEFAULT 0,
    tax_amount            NUMERIC(18,2) NOT NULL DEFAULT 0,
    metadata              JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at            TIMESTAMPTZ NOT NULL,
    updated_at            TIMESTAMPTZ NOT NULL,
    UNIQUE (invoice_id, line_no)
);

CREATE INDEX IF NOT EXISTS idx_fapiao_invoice_lines_invoice
    ON fapiao.invoice_lines(invoice_id);

-- 发票状态流转事件（审计留痕·draft/issued/delivered/red_reversed/void）。
CREATE TABLE IF NOT EXISTS fapiao.invoice_status_events (
    event_id              TEXT PRIMARY KEY,
    invoice_id            TEXT NOT NULL REFERENCES fapiao.invoices(invoice_id) ON DELETE CASCADE,
    organization_id       TEXT NOT NULL,
    from_status           TEXT,
    to_status             TEXT NOT NULL,
    -- 发起人 principal（人 / agent 对等）。
    actor                 TEXT NOT NULL,
    note                  TEXT,
    metadata              JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at            TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_fapiao_invoice_status_events_invoice
    ON fapiao.invoice_status_events(invoice_id);
