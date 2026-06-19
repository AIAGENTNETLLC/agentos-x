-- AgentOS X 办公套件 · 审批引擎（A-10）· approval schema（单租户精简重写）。
-- 重塑自 EOS control-plane migration 0007-0016/0045/0048（多租户 SaaS·org WHERE 过滤）→
-- 单机单租户：organization_id 退化为 InstanceContext 实例级常量、删 enterprise_organizations
-- 外键与多租户 idempotency 复合主键、把会签/或签在步骤级显式建模（EOS 未深建）。
-- 独立 schema·按本 crate 独立编号·不复制 EOS 126 文件（CLAUDE.md migration 铁律）。
-- 首启幂等自建（CREATE SCHEMA IF NOT EXISTS·空库出厂零数据）。
-- 前缀位数 4 位统一（sqlx 铁律·后续 migration 续 0002_… 保持位数）。
-- 与 store.rs ensure_schema 保持一致。

CREATE SCHEMA IF NOT EXISTS approval;

-- 审批模板：多步骤 + 会签/或签/顺签。steps 存 Vec<TemplateStepSpec> JSON。
-- 版本号语义（EOS 0014/0015）：更新模板递增 template_version·在途实例引用快照不受影响。
CREATE TABLE IF NOT EXISTS approval.templates (
    template_id               TEXT PRIMARY KEY,
    -- 实例级常量·来自 InstanceContext（替代 EOS organization_id 多租户过滤）。
    organization_id           TEXT NOT NULL,
    -- 业务键（同实例内唯一·如 expense_claim）。
    template_key              TEXT NOT NULL,
    template_version          INTEGER NOT NULL DEFAULT 1,
    name                      TEXT NOT NULL,
    -- active / archived（归档软删·新发起被引擎拦）。
    status                    TEXT NOT NULL DEFAULT 'active',
    -- 步骤规格 JSON：[{step_index, approvers:[{principal_id,principal_type}], sign_mode}]。
    steps                     JSONB NOT NULL,
    form_schema               JSONB,
    created_by_principal_id   TEXT NOT NULL,
    created_by_principal_type TEXT NOT NULL,
    created_at                TIMESTAMPTZ NOT NULL,
    updated_at                TIMESTAMPTZ NOT NULL,
    archived_at               TIMESTAMPTZ,
    UNIQUE (organization_id, template_key)
);

-- 审批实例。状态机：pending → approved / rejected / withdrawn（终态）。
CREATE TABLE IF NOT EXISTS approval.instances (
    approval_id               TEXT PRIMARY KEY,
    organization_id           TEXT NOT NULL,
    title                     TEXT NOT NULL,
    -- 发起时固化的模板引用 + 快照（模板事后改版不影响在途实例·EOS template_snapshot 语义）。
    template_id               TEXT NOT NULL,
    template_key              TEXT NOT NULL,
    template_version          INTEGER NOT NULL,
    status                    TEXT NOT NULL DEFAULT 'pending',
    applicant_principal_id    TEXT NOT NULL,
    applicant_principal_type  TEXT NOT NULL,
    current_step_index        INTEGER NOT NULL DEFAULT 0,
    total_steps               INTEGER NOT NULL,
    form_data                 JSONB NOT NULL DEFAULT '{}'::jsonb,
    template_snapshot         JSONB NOT NULL,
    form_schema_snapshot      JSONB,
    decision_comment          TEXT,
    created_at                TIMESTAMPTZ NOT NULL,
    updated_at                TIMESTAMPTZ NOT NULL,
    decided_at                TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_approval_instances_org_status
    ON approval.instances (organization_id, status, created_at DESC);

-- 审批步骤行：会签/或签同 step_index 多行（每审批人一行）·sign_mode 标本步模式。
-- 步骤状态机：waiting → pending → approved / rejected / cancelled。
CREATE TABLE IF NOT EXISTS approval.steps (
    step_id                   TEXT PRIMARY KEY,
    approval_id               TEXT NOT NULL REFERENCES approval.instances(approval_id) ON DELETE CASCADE,
    organization_id           TEXT NOT NULL,
    step_index                INTEGER NOT NULL,
    -- sequential（顺签）/ all（会签·全签才过）/ any（或签·任一过即过）。
    sign_mode                 TEXT NOT NULL DEFAULT 'sequential',
    approver_principal_id     TEXT NOT NULL,
    approver_principal_type   TEXT NOT NULL,
    status                    TEXT NOT NULL,
    comment                   TEXT,
    acted_at                  TIMESTAMPTZ,
    created_at                TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_approval_steps_approval_index
    ON approval.steps (approval_id, step_index);

-- 状态事件留痕（每次 submitted/decided/transferred/sign_added/withdrawn/reminded 写一条）。
-- 重塑 EOS 审计语义·单机不删（审计事实源）。
CREATE TABLE IF NOT EXISTS approval.status_events (
    event_id                  TEXT PRIMARY KEY,
    approval_id               TEXT NOT NULL REFERENCES approval.instances(approval_id) ON DELETE CASCADE,
    organization_id           TEXT NOT NULL,
    event_kind                TEXT NOT NULL,
    from_status               TEXT,
    to_status                 TEXT,
    actor_principal_id        TEXT NOT NULL,
    actor_principal_type      TEXT NOT NULL,
    note                      TEXT,
    created_at                TIMESTAMPTZ NOT NULL
);

-- 评论（重塑 EOS migration 0048 enterprise_approval_comments）。
CREATE TABLE IF NOT EXISTS approval.comments (
    comment_id                TEXT PRIMARY KEY,
    approval_id               TEXT NOT NULL REFERENCES approval.instances(approval_id) ON DELETE CASCADE,
    organization_id           TEXT NOT NULL,
    body                      TEXT NOT NULL,
    evidence_refs             JSONB NOT NULL DEFAULT '[]'::jsonb,
    author_principal_id       TEXT NOT NULL,
    author_principal_type     TEXT NOT NULL,
    created_at                TIMESTAMPTZ NOT NULL
);

-- 证据（重塑 EOS migration 0048 enterprise_approval_evidence·带 checksum）。
CREATE TABLE IF NOT EXISTS approval.evidence (
    evidence_id               TEXT PRIMARY KEY,
    approval_id               TEXT NOT NULL REFERENCES approval.instances(approval_id) ON DELETE CASCADE,
    organization_id           TEXT NOT NULL,
    evidence_type             TEXT NOT NULL,
    title                     TEXT NOT NULL,
    uri                       TEXT NOT NULL,
    checksum                  TEXT,
    metadata                  JSONB NOT NULL DEFAULT '{}'::jsonb,
    submitted_by_principal_id   TEXT NOT NULL,
    submitted_by_principal_type TEXT NOT NULL,
    created_at                TIMESTAMPTZ NOT NULL
);
