-- AgentOS X 办公套件 · 项目 / OKR / 绩效（A-14）· project schema（单租户精简重写）。
-- 重写自 EOS control-plane migration 0023(projects) / 0028(work_items/milestones/okr) /
-- 0083(performance kpi/review/one_on_one)（多租户 SaaS·org 外键 + WHERE 过滤）→
-- 单机单租户：organization_id 退化为 InstanceContext 实例级常量、删 enterprise_organizations
-- 外键与 space_id 耦合、把 OKR key_results 从无结构 JSONB 重写为强类型 Vec<KeyResult> JSON、
-- 把项目/工作项/评审/1on1 状态从自由字符串规范为枚举值、补 OKR 父子对齐 parent_objective_id。
-- 独立 schema·按本 crate 独立编号·不复制 EOS 多文件（CLAUDE.md migration 铁律）。
-- 首启幂等自建（CREATE SCHEMA IF NOT EXISTS·空库出厂零数据）。
-- 前缀位数 4 位统一（sqlx 铁律·后续 migration 续 0002_… 保持位数）。
-- 与 store.rs ensure_schema 保持一致。

CREATE SCHEMA IF NOT EXISTS project;

-- 项目：状态机 planning/active/on_hold/completed/cancelled·progress 由工作项聚合写回。
CREATE TABLE IF NOT EXISTS project.projects (
    project_id              TEXT PRIMARY KEY,
    -- 实例级常量·来自 InstanceContext（替代 EOS organization_id 多租户外键过滤）。
    organization_id         TEXT NOT NULL,
    name                    TEXT NOT NULL,
    description             TEXT,
    status                  TEXT NOT NULL DEFAULT 'planning',
    owner_principal_id      TEXT NOT NULL,
    owner_principal_type    TEXT NOT NULL,
    start_date              DATE,
    end_date                DATE,
    -- 0.0~1.0·由 engine::project_progress 聚合工作项 done/counted 写回（EOS 常存 0.0 未算）。
    progress                DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    created_at              TIMESTAMPTZ NOT NULL,
    updated_at              TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_project_projects_org_status
    ON project.projects (organization_id, status, created_at DESC);

-- 工作项：看板状态机 backlog/todo/in_progress/in_review/done/cancelled·parent_id 自引用层级
-- （epic→story→task）·tags JSON。
CREATE TABLE IF NOT EXISTS project.work_items (
    work_item_id            TEXT PRIMARY KEY,
    organization_id         TEXT NOT NULL,
    project_id              TEXT NOT NULL REFERENCES project.projects(project_id) ON DELETE CASCADE,
    item_type               TEXT NOT NULL DEFAULT 'task',
    title                   TEXT NOT NULL,
    description             TEXT,
    status                  TEXT NOT NULL DEFAULT 'backlog',
    priority                TEXT NOT NULL DEFAULT 'medium',
    assignee_principal_id   TEXT,
    assignee_principal_type TEXT,
    parent_id               TEXT REFERENCES project.work_items(work_item_id) ON DELETE SET NULL,
    due_date                DATE,
    tags                    JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_by_principal_id   TEXT NOT NULL,
    created_by_principal_type TEXT NOT NULL,
    created_at              TIMESTAMPTZ NOT NULL,
    updated_at              TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_project_work_items_project
    ON project.work_items (project_id, status);

-- 里程碑：状态 planned/in_progress/reached/missed·work_item_ids 关联工作项 JSON。
CREATE TABLE IF NOT EXISTS project.milestones (
    milestone_id            TEXT PRIMARY KEY,
    organization_id         TEXT NOT NULL,
    project_id              TEXT NOT NULL REFERENCES project.projects(project_id) ON DELETE CASCADE,
    name                    TEXT NOT NULL,
    description             TEXT,
    target_date             DATE NOT NULL,
    status                  TEXT NOT NULL DEFAULT 'planned',
    work_item_ids           JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_at              TIMESTAMPTZ NOT NULL,
    updated_at              TIMESTAMPTZ NOT NULL
);

-- OKR 目标：key_results 存强类型 Vec<KeyResult> JSON（EOS 是无结构 JSONB）·
-- parent_objective_id 支持公司→部门→个人对齐树（EOS 无）·progress 由 engine 加权聚合写回。
CREATE TABLE IF NOT EXISTS project.objectives (
    objective_id            TEXT PRIMARY KEY,
    organization_id         TEXT NOT NULL,
    title                   TEXT NOT NULL,
    owner_principal_id      TEXT NOT NULL,
    owner_principal_type    TEXT NOT NULL,
    project_id              TEXT REFERENCES project.projects(project_id) ON DELETE SET NULL,
    parent_objective_id     TEXT REFERENCES project.objectives(objective_id) ON DELETE SET NULL,
    -- 周期键 YYYY-Qn（如 2026-Q2）。
    period                  TEXT NOT NULL,
    key_results             JSONB NOT NULL DEFAULT '[]'::jsonb,
    progress                DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    created_at              TIMESTAMPTZ NOT NULL,
    updated_at              TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_project_objectives_period
    ON project.objectives (organization_id, period);

-- 绩效 KPI：周期 period·target/current/weight·status active/achieved/missed/cancelled·
-- source_objective_id 溯源 OKR。
CREATE TABLE IF NOT EXISTS project.kpis (
    kpi_id                  TEXT PRIMARY KEY,
    organization_id         TEXT NOT NULL,
    period                  TEXT NOT NULL,
    employee_principal_id   TEXT NOT NULL,
    employee_principal_type TEXT NOT NULL,
    manager_principal_id    TEXT NOT NULL,
    manager_principal_type  TEXT NOT NULL,
    title                   TEXT NOT NULL,
    metric_key              TEXT NOT NULL,
    target_value            DOUBLE PRECISION NOT NULL,
    current_value           DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    unit                    TEXT,
    weight                  DOUBLE PRECISION NOT NULL DEFAULT 1.0,
    status                  TEXT NOT NULL DEFAULT 'active',
    source_objective_id     TEXT REFERENCES project.objectives(objective_id) ON DELETE SET NULL,
    created_by_principal_id   TEXT NOT NULL,
    created_by_principal_type TEXT NOT NULL,
    created_at              TIMESTAMPTZ NOT NULL,
    updated_at              TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_project_kpis_employee
    ON project.kpis (organization_id, period, employee_principal_id, employee_principal_type, status);

-- 绩效评审：状态机 draft/in_progress/submitted/acknowledged/cancelled·纳入 KPI/OKR id JSON。
CREATE TABLE IF NOT EXISTS project.reviews (
    review_id               TEXT PRIMARY KEY,
    organization_id         TEXT NOT NULL,
    period                  TEXT NOT NULL,
    employee_principal_id   TEXT NOT NULL,
    employee_principal_type TEXT NOT NULL,
    manager_principal_id    TEXT NOT NULL,
    manager_principal_type  TEXT NOT NULL,
    status                  TEXT NOT NULL DEFAULT 'draft',
    overall_score           DOUBLE PRECISION,
    summary                 TEXT,
    strengths               JSONB NOT NULL DEFAULT '[]'::jsonb,
    improvements            JSONB NOT NULL DEFAULT '[]'::jsonb,
    kpi_ids                 JSONB NOT NULL DEFAULT '[]'::jsonb,
    objective_ids           JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_by_principal_id   TEXT NOT NULL,
    created_by_principal_type TEXT NOT NULL,
    completed_at            TIMESTAMPTZ,
    created_at              TIMESTAMPTZ NOT NULL,
    updated_at              TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_project_reviews_employee
    ON project.reviews (organization_id, period, employee_principal_id, employee_principal_type, status);

-- 1on1 谈话：状态 scheduled/completed/cancelled·议程/纪要/行动项。
CREATE TABLE IF NOT EXISTS project.one_on_ones (
    one_on_one_id           TEXT PRIMARY KEY,
    organization_id         TEXT NOT NULL,
    period                  TEXT NOT NULL,
    employee_principal_id   TEXT NOT NULL,
    employee_principal_type TEXT NOT NULL,
    manager_principal_id    TEXT NOT NULL,
    manager_principal_type  TEXT NOT NULL,
    scheduled_for           DATE NOT NULL,
    status                  TEXT NOT NULL DEFAULT 'scheduled',
    agenda                  JSONB NOT NULL DEFAULT '[]'::jsonb,
    notes                   TEXT,
    action_items            JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_by_principal_id   TEXT NOT NULL,
    created_by_principal_type TEXT NOT NULL,
    completed_at            TIMESTAMPTZ,
    created_at              TIMESTAMPTZ NOT NULL,
    updated_at              TIMESTAMPTZ NOT NULL
);
