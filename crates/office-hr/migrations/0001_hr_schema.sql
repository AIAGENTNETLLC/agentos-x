-- AgentOS X 办公套件 · 人力资源（A-11）· hr schema（单机单租户·内置 PG）。
-- 从 EOS control-plane migration 0019/0022/0054/0057/0084 提取领域重塑：
--   删 organization_id REFERENCES enterprise_organizations 多租户外壳，
--   组织号退化为 InstanceContext 实例级常量（TEXT 列保留便于审计但不做跨租户 FK）；
--   部门由 EOS 扁平 parent_id 邻接表 → 增强为「邻接表 + 闭包表（closure table）」。
-- 独立 hr schema·按本 crate 独立编号·不复制 EOS 126 文件。
-- 首启幂等自建（与各 store 的 ensure_schema 一致）。前缀 4 位统一（sqlx 铁律）。

CREATE SCHEMA IF NOT EXISTS hr;

-- 部门（邻接表·存 parent_id 便于 UI 直接显父子）。
CREATE TABLE IF NOT EXISTS hr.departments (
    department_id         TEXT PRIMARY KEY,
    organization_id       TEXT NOT NULL,
    name                  TEXT NOT NULL,
    parent_id             TEXT REFERENCES hr.departments(department_id) ON DELETE CASCADE,
    manager_principal_id  TEXT,                       -- person:uuid / agent:uuid（人和 agent 平等）
    status                TEXT NOT NULL DEFAULT 'active',  -- active / archived
    created_at            TIMESTAMPTZ NOT NULL,
    updated_at            TIMESTAMPTZ NOT NULL,
    UNIQUE (organization_id, name)
);

-- 部门闭包表（增强·EOS 无）：每条 (ancestor, descendant, depth)·含自反行 depth=0。
-- 取祖先/后代/子树皆一条普通 SQL；移动用闭包表 O(1) 判环（目标父若在本节点子树内即拒）。
CREATE TABLE IF NOT EXISTS hr.department_closure (
    ancestor_id    TEXT NOT NULL REFERENCES hr.departments(department_id) ON DELETE CASCADE,
    descendant_id  TEXT NOT NULL REFERENCES hr.departments(department_id) ON DELETE CASCADE,
    depth          INTEGER NOT NULL,
    PRIMARY KEY (ancestor_id, descendant_id)
);
CREATE INDEX IF NOT EXISTS idx_hr_department_closure_descendant
    ON hr.department_closure (descendant_id, depth);

-- 岗位（重塑自 enterprise_job_positions·0054）。
CREATE TABLE IF NOT EXISTS hr.job_positions (
    position_id      TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL,
    title            TEXT NOT NULL,
    job_family       TEXT,
    job_level        TEXT,
    rank_order       INTEGER NOT NULL DEFAULT 0,  -- 职级排序·越大越高
    description      TEXT,
    status           TEXT NOT NULL DEFAULT 'active',
    created_at       TIMESTAMPTZ NOT NULL,
    updated_at       TIMESTAMPTZ NOT NULL,
    UNIQUE (organization_id, title, job_level)
);

-- 汇报线（重塑自 enterprise_reporting_lines·0054）。principal_type 折叠进 principal_id 前缀。
CREATE TABLE IF NOT EXISTS hr.reporting_lines (
    line_id                TEXT PRIMARY KEY,
    organization_id        TEXT NOT NULL,
    employee_principal_id  TEXT NOT NULL,
    manager_principal_id   TEXT NOT NULL,
    relationship           TEXT NOT NULL DEFAULT 'direct',  -- direct / dotted
    status                 TEXT NOT NULL DEFAULT 'active',
    created_at             TIMESTAMPTZ NOT NULL,
    updated_at             TIMESTAMPTZ NOT NULL,
    UNIQUE (organization_id, employee_principal_id, relationship)
);

-- 员工档案（重塑自 enterprise_employee_profiles·0022）。
CREATE TABLE IF NOT EXISTS hr.employee_profiles (
    employee_id      TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL,
    principal_id     TEXT NOT NULL,                  -- person:uuid / agent:uuid
    employee_number  TEXT,
    department_id    TEXT REFERENCES hr.departments(department_id) ON DELETE SET NULL,
    position         TEXT,
    hire_date        DATE,
    status           TEXT NOT NULL DEFAULT 'active',  -- active / suspended / terminated
    metadata         JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at       TIMESTAMPTZ NOT NULL,
    updated_at       TIMESTAMPTZ NOT NULL,
    UNIQUE (organization_id, principal_id)
);

-- 入离职/异动（重塑自 enterprise_employee_lifecycle_changes·0084）。状态机 pending→approved/rejected/withdrawn。
CREATE TABLE IF NOT EXISTS hr.employee_lifecycle_changes (
    change_id              TEXT PRIMARY KEY,
    organization_id        TEXT NOT NULL,
    employee_id            TEXT NOT NULL REFERENCES hr.employee_profiles(employee_id) ON DELETE CASCADE,
    change_type            TEXT NOT NULL,             -- onboard / transfer / department_move / offboard
    status                 TEXT NOT NULL DEFAULT 'pending',
    effective_date         DATE NOT NULL,
    from_department_id     TEXT,
    to_department_id       TEXT,
    from_position          TEXT,
    to_position            TEXT,
    reviewer_principal_id  TEXT NOT NULL,
    comment                TEXT,
    decided_at             TIMESTAMPTZ,
    created_at             TIMESTAMPTZ NOT NULL,
    updated_at             TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_hr_lifecycle_changes_employee
    ON hr.employee_lifecycle_changes (organization_id, employee_id, status, effective_date DESC);

-- 考勤记录（重塑自 enterprise_attendance_records·0022）。每员工每日一条。
CREATE TABLE IF NOT EXISTS hr.attendance_records (
    record_id        TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL,
    employee_id      TEXT NOT NULL REFERENCES hr.employee_profiles(employee_id) ON DELETE CASCADE,
    date             DATE NOT NULL,
    clock_in         TIMESTAMPTZ,
    clock_out        TIMESTAMPTZ,
    status           TEXT NOT NULL DEFAULT 'normal',  -- normal / late / early_leave / absent / on_leave
    remark           TEXT,
    created_at       TIMESTAMPTZ NOT NULL,
    updated_at       TIMESTAMPTZ NOT NULL,
    UNIQUE (employee_id, date)
);

-- 请假（重塑自 enterprise_leave_requests·0022/0057）。状态机 pending→approved/rejected/withdrawn。
-- 假别 leave_type 自由文本（避免硬编码国别假别）；多步审批挂 office-approval。
CREATE TABLE IF NOT EXISTS hr.leave_requests (
    leave_id                TEXT PRIMARY KEY,
    organization_id         TEXT NOT NULL,
    applicant_principal_id  TEXT NOT NULL,
    leave_type              TEXT NOT NULL,
    start_date              DATE NOT NULL,
    end_date                DATE NOT NULL,
    reason                  TEXT,
    status                  TEXT NOT NULL DEFAULT 'pending',
    approver_principal_id   TEXT,
    decision_comment        TEXT,
    decided_at              TIMESTAMPTZ,
    created_at              TIMESTAMPTZ NOT NULL,
    updated_at              TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_hr_leave_requests_status
    ON hr.leave_requests (organization_id, status, created_at DESC);
