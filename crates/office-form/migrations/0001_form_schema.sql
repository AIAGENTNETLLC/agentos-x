-- AgentOS X 办公套件 · 表单 / 低代码 schema（A-15）。
-- 与 store::FormStore::ensure_schema 保持一致（首启幂等自建·此文件为离线参考 / 镜像构建期建表）。
-- 单租户：organization_id 是实例级常量（InstanceContext），不做跨租户过滤。

CREATE SCHEMA IF NOT EXISTS form;

-- 表单模板（fields 结构化为 JSONB Vec<FieldDef>）。
CREATE TABLE IF NOT EXISTS form.templates (
    template_id TEXT PRIMARY KEY,
    organization_id TEXT NOT NULL,
    name TEXT NOT NULL,
    fields JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_by_principal_id TEXT NOT NULL,
    created_by_principal_type TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL
);

-- 字段库（org 内 field_key 唯一·可复用字段定义）。
CREATE TABLE IF NOT EXISTS form.field_library (
    entry_id TEXT PRIMARY KEY,
    organization_id TEXT NOT NULL,
    field_key TEXT NOT NULL,
    field JSONB NOT NULL,
    created_by_principal_id TEXT NOT NULL,
    created_by_principal_type TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL,
    UNIQUE (organization_id, field_key)
);

-- 表单提交（form_data 已过校验引擎）。
CREATE TABLE IF NOT EXISTS form.submissions (
    submission_id TEXT PRIMARY KEY,
    organization_id TEXT NOT NULL,
    template_id TEXT NOT NULL REFERENCES form.templates(template_id) ON DELETE CASCADE,
    submitted_by_principal_id TEXT NOT NULL,
    submitted_by_principal_type TEXT NOT NULL,
    form_data JSONB NOT NULL DEFAULT '{}'::jsonb,
    status TEXT NOT NULL DEFAULT 'submitted',
    via_link_token TEXT,
    created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_form_submissions_template
    ON form.submissions (organization_id, template_id, created_at DESC);

-- 填写链接（token 全局唯一·可分享外部匿名填写）。
CREATE TABLE IF NOT EXISTS form.fill_links (
    link_id TEXT PRIMARY KEY,
    organization_id TEXT NOT NULL,
    template_id TEXT NOT NULL REFERENCES form.templates(template_id) ON DELETE CASCADE,
    token TEXT NOT NULL UNIQUE,
    status TEXT NOT NULL DEFAULT 'active',
    expires_at TIMESTAMPTZ,
    created_by_principal_id TEXT NOT NULL,
    created_by_principal_type TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL
);

-- 低代码数据模型（fields 复用表单字段·views 原样存）。
CREATE TABLE IF NOT EXISTS form.data_models (
    model_id TEXT PRIMARY KEY,
    organization_id TEXT NOT NULL,
    name TEXT NOT NULL,
    fields JSONB NOT NULL DEFAULT '[]'::jsonb,
    views JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_by_principal_id TEXT NOT NULL,
    created_by_principal_type TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL,
    UNIQUE (organization_id, name)
);

-- 低代码数据记录（数据模型一行·data 已过模型字段校验）。
CREATE TABLE IF NOT EXISTS form.data_records (
    record_id TEXT PRIMARY KEY,
    organization_id TEXT NOT NULL,
    model_id TEXT NOT NULL REFERENCES form.data_models(model_id) ON DELETE CASCADE,
    data JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_by_principal_id TEXT NOT NULL,
    created_by_principal_type TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_form_data_records_model
    ON form.data_records (organization_id, model_id, created_at DESC);

-- 自动化规则（trigger / action 结构化 JSON·org 内 name 唯一）。
CREATE TABLE IF NOT EXISTS form.automation_rules (
    rule_id TEXT PRIMARY KEY,
    organization_id TEXT NOT NULL,
    name TEXT NOT NULL,
    trigger_config JSONB NOT NULL,
    action_config JSONB NOT NULL,
    status TEXT NOT NULL DEFAULT 'active',
    created_by_principal_id TEXT NOT NULL,
    created_by_principal_type TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL,
    UNIQUE (organization_id, name)
);

-- 自动化运行（幂等·骨架状态机·动作执行结果留桩）。
CREATE TABLE IF NOT EXISTS form.automation_runs (
    run_id TEXT PRIMARY KEY,
    organization_id TEXT NOT NULL,
    rule_id TEXT NOT NULL REFERENCES form.automation_rules(rule_id) ON DELETE CASCADE,
    idempotency_key TEXT NOT NULL,
    trigger_payload JSONB NOT NULL DEFAULT '{}'::jsonb,
    status TEXT NOT NULL DEFAULT 'queued',
    result_payload JSONB,
    error_code TEXT,
    requested_by_principal_id TEXT NOT NULL,
    requested_by_principal_type TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL,
    completed_at TIMESTAMPTZ,
    UNIQUE (organization_id, rule_id, idempotency_key)
);
CREATE INDEX IF NOT EXISTS idx_form_automation_runs_rule
    ON form.automation_runs (organization_id, rule_id, status, created_at DESC);
