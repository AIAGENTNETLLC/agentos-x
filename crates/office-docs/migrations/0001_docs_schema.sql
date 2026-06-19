-- AgentOS X 办公套件 · 文档知识库（A-3）· docs schema（重塑自 EOS docs 域·删多租户外壳）。
-- 独立 schema·按本 crate 独立编号·不与 EOS 126 migration 混（施工方案 §4）。
-- 首启幂等自建（CREATE SCHEMA IF NOT EXISTS·空库出厂零数据）。
-- 前缀位数 4 位统一（sqlx 铁律·后续 migration 续 0002_… 保持位数）。
--
-- 单租户重塑：organization_id 来自 InstanceContext 实例级常量（非多租户 WHERE scope）。
-- EOS 源对照：
--   enterprise_spaces                    → docs.spaces（删 owner_principal_type 拆分·保留 owner）
--   enterprise_documents                 → docs.documents（content 移到版本表·头表只留当前版本指针）
--   （EOS 无版本表）                      → docs.document_versions（重塑新增·多版本/版本历史）
--   enterprise_document_acl_entries      → docs.document_acl（删 inherited_from_space/exception 多租户继承语义·单机本地角色直授）
--   enterprise_knowledge_articles        → docs.knowledge_articles
--   （EOS 文章直挂 space·无独立分类树）   → docs.knowledge_categories（重塑新增·知识库分类）
--   enterprise_knowledge_search_logs     → docs.knowledge_search_logs（搜索骨架）

CREATE SCHEMA IF NOT EXISTS docs;

-- 空间（文档归属容器·个人 / 团队 / 知识库）。单租户：organization_id 实例级常量。
CREATE TABLE IF NOT EXISTS docs.spaces (
    space_id        TEXT PRIMARY KEY,
    organization_id TEXT NOT NULL,
    name            TEXT NOT NULL,
    -- 空间类型：personal（个人）/ team（团队）/ knowledge_base（知识库）。
    space_type      TEXT NOT NULL DEFAULT 'team',
    -- 空间属主（principal·人/agent 对等·person:<uuid> / agent:<uuid>）。
    owner_principal TEXT NOT NULL,
    -- 状态：active / archived。
    status          TEXT NOT NULL DEFAULT 'active',
    created_at      TIMESTAMPTZ NOT NULL,
    updated_at      TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_docs_spaces_org_created
    ON docs.spaces (organization_id, created_at DESC);

-- 文档头：一篇文档一行。content 不放头表（移到版本表）·头表持「当前版本」指针。
CREATE TABLE IF NOT EXISTS docs.documents (
    document_id        TEXT PRIMARY KEY,
    organization_id    TEXT NOT NULL,
    space_id           TEXT NOT NULL REFERENCES docs.spaces(space_id) ON DELETE CASCADE,
    title              TEXT NOT NULL,
    slug               TEXT NOT NULL,
    -- 文档类型：doc（富文档）/ sheet（表格）/ wiki（wiki 页）。
    doc_type           TEXT NOT NULL DEFAULT 'doc',
    -- 状态机：draft → published →（archived）。
    status             TEXT NOT NULL DEFAULT 'draft',
    -- 当前版本号（指向 document_versions.version_no·随发布/编辑递增）。
    current_version    INTEGER NOT NULL DEFAULT 0,
    author_principal   TEXT NOT NULL,
    created_at         TIMESTAMPTZ NOT NULL,
    updated_at         TIMESTAMPTZ NOT NULL,
    UNIQUE (space_id, slug)
);

CREATE INDEX IF NOT EXISTS idx_docs_documents_space_created
    ON docs.documents (space_id, created_at DESC);

-- 文档版本历史（重塑新增·EOS 无此表）。每次保存/发布产生不可变一行·永久版本历史。
CREATE TABLE IF NOT EXISTS docs.document_versions (
    version_id       TEXT PRIMARY KEY,
    document_id      TEXT NOT NULL REFERENCES docs.documents(document_id) ON DELETE CASCADE,
    organization_id  TEXT NOT NULL,
    -- 版本号（单文档内自增·1 起）。
    version_no       INTEGER NOT NULL,
    -- 版本内容（富文本 JSON / 表格 JSON）。
    content          JSONB NOT NULL DEFAULT '{}'::jsonb,
    -- 版本说明（本次改了啥·可选）。
    change_note      TEXT,
    edited_by        TEXT NOT NULL,
    created_at       TIMESTAMPTZ NOT NULL,
    UNIQUE (document_id, version_no)
);

CREATE INDEX IF NOT EXISTS idx_docs_document_versions_doc
    ON docs.document_versions (document_id, version_no DESC);

-- 文档 ACL（单机本地角色直授·删 EOS inherited_from_space / exception 多租户继承语义）。
CREATE TABLE IF NOT EXISTS docs.document_acl (
    acl_id          TEXT PRIMARY KEY,
    document_id     TEXT NOT NULL REFERENCES docs.documents(document_id) ON DELETE CASCADE,
    organization_id TEXT NOT NULL,
    -- 授权主体类型：principal（具体人/agent）/ role（本地角色）/ everyone（全员）。
    subject_kind    TEXT NOT NULL,
    -- 主体标识（subject_kind=everyone 时为空串）。
    subject_id      TEXT NOT NULL DEFAULT '',
    -- 访问级别：viewer < commenter < editor < owner（有序·见 AccessLevel）。
    access_level    TEXT NOT NULL DEFAULT 'viewer',
    granted_by      TEXT NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL,
    UNIQUE (document_id, subject_kind, subject_id)
);

CREATE INDEX IF NOT EXISTS idx_docs_document_acl_doc
    ON docs.document_acl (document_id, access_level);

-- 知识库分类（重塑新增·树形·parent_id 自引用）。
CREATE TABLE IF NOT EXISTS docs.knowledge_categories (
    category_id      TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL,
    name             TEXT NOT NULL,
    parent_id        TEXT REFERENCES docs.knowledge_categories(category_id) ON DELETE SET NULL,
    -- 同级排序权重（小在前）。
    sort_order       INTEGER NOT NULL DEFAULT 0,
    created_at       TIMESTAMPTZ NOT NULL,
    updated_at       TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_docs_knowledge_categories_parent
    ON docs.knowledge_categories (organization_id, parent_id, sort_order);

-- 知识库文章（从文档发布而来·挂分类·带标签）。
CREATE TABLE IF NOT EXISTS docs.knowledge_articles (
    article_id          TEXT PRIMARY KEY,
    organization_id     TEXT NOT NULL,
    -- 来源文档（一篇文档发布为一篇文章·可空表示独立录入）。
    document_id         TEXT REFERENCES docs.documents(document_id) ON DELETE SET NULL,
    category_id         TEXT REFERENCES docs.knowledge_categories(category_id) ON DELETE SET NULL,
    title               TEXT NOT NULL,
    -- 标签（JSON 数组·搜索/筛选用）。
    labels              JSONB NOT NULL DEFAULT '[]'::jsonb,
    -- 状态：published / archived。
    status              TEXT NOT NULL DEFAULT 'published',
    published_by        TEXT NOT NULL,
    published_at        TIMESTAMPTZ NOT NULL,
    updated_at          TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_docs_knowledge_articles_category
    ON docs.knowledge_articles (organization_id, category_id, published_at DESC);

-- 知识库搜索日志（搜索骨架·记录查询 + 命中数·后续接全文/向量检索）。
CREATE TABLE IF NOT EXISTS docs.knowledge_search_logs (
    log_id           TEXT PRIMARY KEY,
    organization_id  TEXT NOT NULL,
    query            TEXT NOT NULL,
    result_count     INTEGER NOT NULL DEFAULT 0,
    asked_by         TEXT NOT NULL,
    -- 检索模式：keyword（关键词·当前骨架）/ semantic（向量·后置）。
    retrieval_mode   TEXT NOT NULL DEFAULT 'keyword',
    created_at       TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_docs_knowledge_search_logs_org_created
    ON docs.knowledge_search_logs (organization_id, created_at DESC);
