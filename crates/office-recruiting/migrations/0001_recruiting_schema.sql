-- AgentOS X 办公套件 · 招聘（recruiting）· recruiting schema（单机单租户·内置 PG）。
-- 照 office-hr 范式：组织号退化为 InstanceContext 实例级常量（TEXT 列保留便于审计·不做跨 schema FK）。
-- 独立 recruiting schema·按本 crate 独立编号·首启幂等自建（与各 store 的 ensure_schema 一致）。
-- 前缀 4 位统一（sqlx 铁律）。
--
-- 4 表：job（职位·状态机 draft→open→on_hold→closed）/ candidate（候选人·状态机 applied→
--   screening→interview→offer→hired·任意非终态→rejected）/ interview（面试轮次·result pending→pass/fail）
--   / offer（offer·状态机 issued→accepted/declined/withdrawn）。
-- department_id 软关联 hr.departments（可空·无 FK·避免强耦合 hr schema 生命周期）。

CREATE SCHEMA IF NOT EXISTS recruiting;

-- 职位。
CREATE TABLE IF NOT EXISTS recruiting.job (
    job_id           TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL,
    title            TEXT NOT NULL,
    department_id    TEXT,                            -- 软关联 hr.departments·可空·无跨 schema FK
    description      TEXT,
    headcount        INTEGER NOT NULL DEFAULT 1,
    status           TEXT NOT NULL DEFAULT 'draft',   -- draft / open / on_hold / closed
    published_at     TIMESTAMPTZ,
    created_at       TIMESTAMPTZ NOT NULL,
    updated_at       TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_recruiting_job_status
    ON recruiting.job (organization_id, status, created_at DESC);

-- 候选人。
CREATE TABLE IF NOT EXISTS recruiting.candidate (
    candidate_id     TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL,
    job_id           TEXT NOT NULL REFERENCES recruiting.job(job_id) ON DELETE CASCADE,
    name             TEXT NOT NULL,
    email            TEXT,
    phone            TEXT,
    resume_ref       TEXT,                            -- 简历附件指针（外部库 doc_ref）
    source           TEXT,                            -- 渠道（自由文本：内推/招聘网站/猎头…）
    stage            TEXT NOT NULL DEFAULT 'applied', -- applied / screening / interview / offer / hired / rejected
    created_at       TIMESTAMPTZ NOT NULL,
    updated_at       TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_recruiting_candidate_job
    ON recruiting.candidate (organization_id, job_id, stage, created_at DESC);

-- 面试。
CREATE TABLE IF NOT EXISTS recruiting.interview (
    interview_id            TEXT PRIMARY KEY,
    organization_id         TEXT NOT NULL,
    candidate_id            TEXT NOT NULL REFERENCES recruiting.candidate(candidate_id) ON DELETE CASCADE,
    round                   INTEGER NOT NULL DEFAULT 1,
    scheduled_at            TIMESTAMPTZ NOT NULL,
    interviewer_principal_id TEXT NOT NULL,           -- person:uuid / agent:uuid（人和 agent 平等）
    mode                    TEXT NOT NULL DEFAULT 'onsite',  -- onsite / video / phone
    result                  TEXT,                     -- NULL=pending / pass / fail
    score                   INTEGER,
    feedback                TEXT,
    created_at              TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_recruiting_interview_candidate
    ON recruiting.interview (organization_id, candidate_id, round);

-- offer（对外承诺·issue 需审批门）。
CREATE TABLE IF NOT EXISTS recruiting.offer (
    offer_id              TEXT PRIMARY KEY,
    organization_id       TEXT NOT NULL,
    candidate_id          TEXT NOT NULL REFERENCES recruiting.candidate(candidate_id) ON DELETE CASCADE,
    status                TEXT NOT NULL DEFAULT 'issued',  -- issued / accepted / declined / withdrawn
    salary                TEXT,                       -- 自由文本（避免硬编码币种/结构）
    start_date            DATE,
    terms                 TEXT,
    issued_by_principal_id TEXT NOT NULL,
    decided_at            TIMESTAMPTZ,
    created_at            TIMESTAMPTZ NOT NULL,
    updated_at            TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_recruiting_offer_candidate
    ON recruiting.offer (organization_id, candidate_id, status);
