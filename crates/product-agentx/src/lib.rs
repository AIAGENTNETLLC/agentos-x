pub mod agent_comm;
// B1 协调底座：职能类型（与权限级 AgentRole / 自由文本 persona.role 正交）
pub mod agent_function;
// A-2 Forge V2 API 客户端（缺口 2 闭合·客户端层）
pub mod forge_v2_client;
// A-3 Forge 主动调度器（缺口 2 闭合·调度层·inbox → 路由职能 → 派单 → 回写）
pub mod forge_scheduler;
// B-1 Fleet Runtime 名册与跨机路由底座（缺口 1 闭合·结构层）
pub mod fleet_roster;
// B-2 跨 daemon Unix socket IPC（缺口 1 闭合·同机跨进程通信层）
pub mod fleet_ipc;
// B-3 跨机 TCP fleet runtime（缺口 1 闭合·跨机通信层）
pub mod fleet_tcp;
// B-5 fleet mTLS + 树根密钥派生对齐（缺口 1 闭合·跨机通信安全层）
pub mod fleet_tls;
// B1 协调底座：职能 agent 进程模型 + 名册 + 真 intra-daemon 路由
pub mod functional_agent;
// B3/B4 胜任链路：能力注册表 + 富能力描述（替 stub tool.search·职能能力包/检索）
pub mod capability_registry;
pub mod agent_id;
pub mod browser_state;
pub mod desktop_browser;
pub mod chrome_profile;
pub mod chrome_tools;
pub mod api;
// WP-1: 人设与关系记忆存储（地基）
pub mod persona;
pub mod relationship;
// WP-2: 观察蒸馏引擎
pub mod persona_observer;
pub mod authz;
pub mod capability;
pub mod command;
pub mod config;
pub mod llm_profiles;
pub mod conflict;
pub mod connector_host;
pub mod contracts;
pub mod context;
pub mod conversation;
pub mod dashboard_probe;
/// OS 系统维生闭环（CPU/内存/磁盘监测 + 策略清理 + 回执）· 产品默认能力非 AGPK。
pub mod host_housekeep;
/// 全局资源调度（CPU/内存/GPU · DEVPLAN 2026-08-07 · P0–P3）
pub mod resource;
pub mod desktop_env;
/// Desktop IME control for agent (fcitx factory · ime.status/set/toggle)
pub mod ime_control;
pub mod cluster_network;
pub mod user_management;
pub mod user_services;
pub mod auth_login;
/// 人会话：主账号（IM account-login）/ 访客（kent 2026-07-12 真源）
pub mod human_session;
/// Desktop 方案③：AGIN→IM 登记/绑定/HMAC 发信 + 深链 + 预装清单（D1–D7）
pub mod desktop_scheme3;
/// IM Talk 本机 agent 状态投影（agent-status.json · 无密钥）
pub mod im_agent_status_projection;
/// 树根 SESSION_DEVICE：device 注册 + session 静默续期
pub mod root_session;
pub mod app_launcher;
pub mod package_manager;
// AGPK: Agent Package lifecycle facade (first-class; pairs with AGIN). Spec D1–D9.
pub mod agpk;
pub mod hardware_probe;
pub mod driver_manager;
pub mod screen_lock;
pub mod printer_manager;
pub mod scanner_manager;
pub mod camera_manager;
pub mod bio_manager;
pub mod process_manager;
pub mod projection_manager;
pub mod live_view;
pub mod state_checkpoint;
pub mod audit_chain;
pub mod plan_replan;
pub mod task_control;
pub mod preference_store;
// ─── Wave 7 Batch 2：能力进化 + 多模态输入（P2/P3） ──────────────────────────
pub mod capability_combination;
pub mod capability_planner;
pub mod intent_parser;
pub mod voice_input;
pub mod gesture_input;
pub mod coordinator;
pub mod credential;
pub mod delivery;
pub mod delivery_loop;
pub mod deploy;
pub mod embedding;
pub mod embedding_onnx;
pub mod evidence;
pub mod firstboot_apply;
pub mod identity;
pub mod gateway_signer;
pub mod im_channel;
pub mod im_conversation;
pub mod install;
pub mod install_disk;
pub mod learning;
pub mod learning_loop;
pub mod lifecycle;
pub mod manifest;
pub mod mainchain;
pub mod market_client;
pub mod mcp_client;
pub mod memory;
pub mod network;
pub mod nl_execution;
pub mod office_bridge;
pub mod office_mount;
pub mod packager;
pub mod pg_embedded;
pub mod planner;
pub mod platform;
pub mod policy;
pub mod registration;
pub mod rollout;
pub mod os_init;
/// 成熟 OS 设置汇总门面（网络/会话/防火墙/用户/驱动/Office 状态）
pub mod os_settings;
pub mod ota_product;
pub mod ota_notify;
pub mod ota_verify;
pub mod runtime;
/// Desktop α system kernel control surface (FR-KNL/GOL/UIP/CMP/LS/LH) — not an App.
pub mod kernel;
pub mod self_drive;
pub mod self_monitor;
pub mod setup;
pub mod skill_manual;
pub mod software_ecosystem;
pub mod state_store;
pub mod state_sync;
pub mod system;
pub mod tool_executor;
pub mod trace;
pub mod upgrade;
/// Phase 4: D-Bus client for agentos-updated (talks to the OTA control-plane daemon).
pub mod upgrade_dbus_client;
pub mod usb_storage;
pub mod watchdog;
