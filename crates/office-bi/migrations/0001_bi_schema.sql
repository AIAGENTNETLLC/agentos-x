-- AgentOS X 办公套件 · BI / 报表（A-16）· bi schema（单租户最小重写）。
-- 重塑自 EOS control-plane migration 0021 announcements_reports / 0085 bi_reporting_closure
-- （多租户 SaaS·org WHERE 过滤 + datasource 跨库联邦 + 行级掩码 + 导出审批 + 异步 query
-- execution）→ 单机单租户：organization_id 退化为 InstanceContext 实例级常量、
-- 删 enterprise_organizations 外键、删 datasource/masking/export_approval/query_execution 重壳、
-- 删公告已读统计（read_count/reads 明细）。单机本地 BI 价值有限·只做轻骨架。
-- 独立 schema·按本 crate 独立编号·不复制 EOS 文件（CLAUDE.md migration 铁律）。
-- 首启幂等自建（CREATE SCHEMA IF NOT EXISTS·空库出厂零数据）。
-- 前缀位数 4 位统一（sqlx 铁律·后续 migration 续 0002_… 保持位数）。
-- 与 store.rs ensure_schema 保持一致。

CREATE SCHEMA IF NOT EXISTS bi;

-- 数据集定义：一条只读 SQL 模板（查内置 PG 各 office schema 的视图）。
-- 重塑自 EOS bi metric query_template + datasource·单机本地无跨库 datasource 概念。
CREATE TABLE IF NOT EXISTS bi.datasets (
    dataset_id                TEXT PRIMARY KEY,
    -- 实例级常量·来自 InstanceContext（替代 EOS organization_id 多租户过滤）。
    organization_id           TEXT NOT NULL,
    -- 业务键（同实例内唯一·如 approval_instances）。
    dataset_key               TEXT NOT NULL,
    name                      TEXT NOT NULL,
    description               TEXT,
    -- 只读 SQL 模板（指标在此基础上套聚合·见 engine::render_metric_sql）。
    sql_template              TEXT NOT NULL,
    -- active / archived。
    status                    TEXT NOT NULL DEFAULT 'active',
    created_by_principal_id   TEXT NOT NULL,
    created_by_principal_type TEXT NOT NULL,
    created_at                TIMESTAMPTZ NOT NULL,
    updated_at                TIMESTAMPTZ NOT NULL,
    UNIQUE (organization_id, dataset_key)
);

-- 指标定义：聚合算子 + 列·指向数据集。
-- 重塑自 EOS enterprise_bi_metric_definitions（删 datasource_id / masking_policy / query_execution）。
CREATE TABLE IF NOT EXISTS bi.metrics (
    metric_id                 TEXT PRIMARY KEY,
    organization_id           TEXT NOT NULL,
    metric_key                TEXT NOT NULL,
    name                      TEXT NOT NULL,
    description               TEXT,
    -- 引用的数据集业务键。
    dataset_key               TEXT NOT NULL,
    -- 聚合算子：count/sum/avg/min/max。
    aggregation               TEXT NOT NULL,
    -- 聚合列（count 时可为 '*'·其余必须具体数值列）。
    column_name               TEXT NOT NULL,
    -- 单位（可选·UI 展示）。
    unit                      TEXT,
    status                    TEXT NOT NULL DEFAULT 'active',
    created_by_principal_id   TEXT NOT NULL,
    created_by_principal_type TEXT NOT NULL,
    created_at                TIMESTAMPTZ NOT NULL,
    updated_at                TIMESTAMPTZ NOT NULL,
    UNIQUE (organization_id, metric_key)
);

-- 仪表板：卡片布局·引用指标。cards 存 Vec<DashboardCard> JSON。
-- 重塑自 EOS enterprise_bi_dashboards（删 source_metric_ids 冗余·卡片本身已带 metric_key）。
CREATE TABLE IF NOT EXISTS bi.dashboards (
    dashboard_id              TEXT PRIMARY KEY,
    organization_id           TEXT NOT NULL,
    dashboard_key             TEXT NOT NULL,
    name                      TEXT NOT NULL,
    description               TEXT,
    -- 卡片布局 JSON：[{title, metric_key, row, col, width, height}]。
    cards                     JSONB NOT NULL DEFAULT '[]'::jsonb,
    status                    TEXT NOT NULL DEFAULT 'active',
    owner_principal_id        TEXT NOT NULL,
    owner_principal_type      TEXT NOT NULL,
    created_at                TIMESTAMPTZ NOT NULL,
    updated_at                TIMESTAMPTZ NOT NULL,
    UNIQUE (organization_id, dashboard_key)
);

-- 公告：重塑 EOS 0021 enterprise_announcements（删 read_count / reads 明细 / scope_department_ids）。
-- status: active 表已发布·archived 表撤下。
CREATE TABLE IF NOT EXISTS bi.announcements (
    announcement_id           TEXT PRIMARY KEY,
    organization_id           TEXT NOT NULL,
    title                     TEXT NOT NULL,
    body                      TEXT NOT NULL,
    status                    TEXT NOT NULL DEFAULT 'active',
    published_by_principal_id TEXT NOT NULL,
    published_by_principal_type TEXT NOT NULL,
    published_at              TIMESTAMPTZ NOT NULL,
    updated_at                TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_bi_announcements_org_published
    ON bi.announcements (organization_id, published_at DESC);
