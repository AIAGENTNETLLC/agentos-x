//! B-1 FleetRoster：Fleet Runtime 名册与跨机路由底座（缺口 1 闭合·结构层）。
//!
//! 在 [`FunctionalAgentRoster`]（进程内多职能 agent 路由）之上叠加 `RemotePeer` 维度，
//! 使 daemon 既能投递本机职能 agent，也能跨机派发到 peer daemon 的职能 agent。
//!
//! ## 三层职责
//!
//! 1. **local**（[`FunctionalAgentRoster`]）：本 daemon 内多职能 agent 进程模型 + 进程内路由。
//! 2. **peers**（`HashMap<peer_id, RemotePeer>`）：已知 peer daemon 的元数据
//!    （principal_id/listen_addr/fleet_id/organization_id/functions_offered/heartbeat/state）。
//! 3. **spool**（`HashMap<peer_id, VecDeque<AgentMessage>>`）：peer 离线时的收件箱落盘前缓存。
//!
//! ## 5 路由语义（B-4 跨机扩展·本层只留接口）
//!
//! - `Direct`：recipient 在 local → 投 local；在 peer → 投 peer；peer 离线 → 落 spool。
//! - `Broadcast`：本机全部活跃 agent + 全部 online peer。
//! - `Topic`：订阅表过滤（local agent + subscribed peer）。
//! - `Fleet`：同 `fleet_id` 的 local agent + peer。
//! - `Organization`：同 `organization_id` 的 local agent + peer。
//!
//! ## 与 FunctionalAgentRoster 的关系
//!
//! `FleetRoster` 不替代 `FunctionalAgentRoster`，而是**包装**它：
//! - local 字段是 `Mutex<FunctionalAgentRoster>`，仍承载进程内路由（[`route`] 的 local 分支）。
//! - 进程内 agent 的 spawn/stop/drain_inbox 等接口经 `local()` 透传，不重写。
//!
//! 跨机 TCP transport（B-3）/ mTLS（B-5）/ 离线 spool 持久化（B-6）在后续层接入；
//! 本层只管结构 + 路由决策（不真发网络包·网络层在 B-3）。
//!
//! [`route`]: FleetRoster::route
//! [`FunctionalAgentRoster`]: crate::functional_agent::FunctionalAgentRoster

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use crate::agent_comm::{AgentMessage, ChannelType};
use crate::agent_function::AgentFunction;
use crate::functional_agent::FunctionalAgentRoster;

/// 远端 peer daemon 的在线状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerState {
    /// 在线（最近心跳在阈值内）。
    Online,
    /// 离线（心跳超时或显式 mark offline）。
    Offline,
    /// 已退役（永久下线·不再重连）。
    Decommissioned,
}

/// 远端 peer daemon 元数据（FleetRoster.peers 的一项）。
///
/// 一个 peer = 另一个 daemon 进程，携带其 principal_id、监听地址、所属 fleet/org、
/// 它能提供的职能集合（用于跨机 `dispatch_to_function` 路由）。
#[derive(Debug, Clone)]
pub struct RemotePeer {
    /// peer 唯一 id（通常 = peer daemon 的 daemon_id）。
    pub peer_id: String,
    /// peer 的 principal_id（agent 身份·用于 Direct 路由匹配 recipient_agin）。
    pub principal_id: String,
    /// peer 监听地址（TCP 跨机连接用·B-3 真连）。
    pub listen_addr: SocketAddr,
    /// peer 所属 fleet_id（Fleet 路由过滤用）。
    pub fleet_id: Option<String>,
    /// peer 所属 organization_id（Organization 路由过滤用）。
    pub organization_id: Option<String>,
    /// peer 能提供的职能集合（跨机 dispatch_to_function 路由用）。
    pub functions_offered: HashSet<AgentFunction>,
    /// 最近一次心跳时刻（app-level Ping/Pong·B-3 接入）。
    pub last_heartbeat: Instant,
    /// 当前在线状态。
    pub state: PeerState,
}

impl RemotePeer {
    /// 是否在线（state == Online）。
    pub fn is_online(&self) -> bool {
        self.state == PeerState::Online
    }
}

/// `dispatch_to_function` 的派发目标（local agent 或 remote peer）。
#[derive(Debug, Clone)]
pub enum DispatchTarget {
    /// 派给本机某 agent（agent_id）。
    Local(String),
    /// 派给远端 peer 的某 agent（agent_id 可选 = peer 自己挑实例）。
    Remote {
        peer_id: String,
        agent_id: Option<String>,
    },
    /// peer 离线 → 消息落 spool（等 peer 重连 push）。
    Spooled { peer_id: String },
    /// 该职能无任何 local 实例 + 无任何 online peer 提供 → 无法派发。
    None,
}

/// `route` 的路由结果（计数 + 分类·供调用方做 evidence/审计）。
#[derive(Debug, Clone, Default)]
pub struct RoutingOutcome {
    /// 本机送达的消息数。
    pub local_delivered: usize,
    /// 跨机送达的 peer_id 列表（online peer）。
    pub remote_delivered: Vec<String>,
    /// 落 spool 的 peer_id 列表（offline peer）。
    pub spooled: Vec<String>,
    /// 未找到收件人（Direct 专属）。
    pub no_recipient: bool,
}

impl RoutingOutcome {
    pub fn total_delivered(&self) -> usize {
        self.local_delivered + self.remote_delivered.len()
    }
}

/// Fleet Runtime 名册（local 多职能 agent + remote peer + spool）。
///
/// 包装 [`FunctionalAgentRoster`] 并叠加跨机维度；线程安全（`Mutex`/`RwLock`）。
/// 持有方式：runtime.rs 持有 `Arc<FleetRoster>` 替换原 `Arc<Mutex<FunctionalAgentRoster>>`。
pub struct FleetRoster {
    /// 本机职能 agent 名册（进程内路由）。
    /// Mutex 而非 RwLock：FunctionalAgentRoster 的 route/dispatch_to_function 取 `&mut self`。
    local: Mutex<FunctionalAgentRoster>,
    /// peer_id → RemotePeer。
    peers: Mutex<HashMap<String, RemotePeer>>,
    /// topic → 订阅者集合（local agent_id + peer_id 混存·Topic 路由过滤用）。
    subscriptions: Mutex<HashMap<String, HashSet<String>>>,
    /// peer_id → 离线收件队列（peer 重连时 push 后清空）。
    spool: Mutex<HashMap<String, VecDeque<AgentMessage>>>,
    /// 本 daemon 所属 fleet_id（Fleet 路由过滤用·注册时设置）。
    local_fleet_id: Mutex<Option<String>>,
    /// 本 daemon 所属 organization_id（Organization 路由过滤用·注册时设置）。
    local_org_id: Mutex<Option<String>>,
    /// B-6：AGENTX_HOME 路径（Some 时 spool 持久化到 `home/fleet/spool/<peer_id>/<msg_id>.json`；
    /// None 时纯内存）。构造时注入·运行时不变。
    home: Option<PathBuf>,
}

impl std::fmt::Debug for FleetRoster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FleetRoster")
            .field("local_agents", &self.local.lock().map(|r| r.list().len()).unwrap_or(0))
            .field("peers_count", &self.peers.lock().map(|r| r.len()).unwrap_or(0))
            .field("spool_count", &self.spool.lock().map(|r| r.len()).unwrap_or(0))
            .field("home", &self.home)
            .finish()
    }
}

impl Default for FleetRoster {
    fn default() -> Self {
        Self::new(FunctionalAgentRoster::new())
    }
}

impl FleetRoster {
    /// 构造 FleetRoster（传入已有的 FunctionalAgentRoster 作为 local·纯内存·无持久化）。
    pub fn new(local: FunctionalAgentRoster) -> Self {
        Self {
            local: Mutex::new(local),
            peers: Mutex::new(HashMap::new()),
            subscriptions: Mutex::new(HashMap::new()),
            spool: Mutex::new(HashMap::new()),
            local_fleet_id: Mutex::new(None),
            local_org_id: Mutex::new(None),
            home: None,
        }
    }

    /// B-6：构造带 AGENTX_HOME 的 FleetRoster（spool 持久化到 `home/fleet/spool/`）。
    pub fn new_with_home(local: FunctionalAgentRoster, home: PathBuf) -> Self {
        Self {
            local: Mutex::new(local),
            peers: Mutex::new(HashMap::new()),
            subscriptions: Mutex::new(HashMap::new()),
            spool: Mutex::new(HashMap::new()),
            local_fleet_id: Mutex::new(None),
            local_org_id: Mutex::new(None),
            home: Some(home),
        }
    }

    /// B-6：注入 AGENTX_HOME（builder 风格·启用 spool 持久化）。
    pub fn with_home(mut self, home: PathBuf) -> Self {
        self.home = Some(home);
        self
    }

    /// B-6：返回 AGENTX_HOME（None=纯内存模式）。
    pub fn home(&self) -> Option<&std::path::Path> {
        self.home.as_deref()
    }

    /// B-6：spool 目录 = `home/fleet/spool/<peer_id>/`。home=None 时返 None。
    fn spool_dir(&self, peer_id: &str) -> Option<PathBuf> {
        self.home.as_ref().map(|h| h.join("fleet").join("spool").join(peer_id))
    }

    /// B-6：把一条消息持久化到 spool 文件（best-effort·失败仅 log·不崩·不阻塞路由）。
    fn spool_write_file(&self, peer_id: &str, msg: &AgentMessage) {
        let Some(dir) = self.spool_dir(peer_id) else {
            return; // home=None·纯内存
        };
        if let Err(e) = std::fs::create_dir_all(&dir) {
            tracing::warn!("[b6] create spool dir {:?} failed: {e}", dir);
            return;
        }
        let path = dir.join(format!("{}.json", msg.message_id));
        match serde_json::to_string_pretty(msg) {
            Ok(json) => {
                if let Err(e) = std::fs::write(&path, json) {
                    tracing::warn!("[b6] write spool file {:?} failed: {e}", path);
                }
            }
            Err(e) => tracing::warn!("[b6] serialize spool msg {} failed: {e}", msg.message_id),
        }
    }

    /// B-6：从 spool 目录读全部消息文件（重启恢复 + spool_for 合并用）。
    /// 文件保留（不删）·等 `ack_spool` 删。读失败跳过该文件。
    fn spool_read_files(&self, peer_id: &str) -> Vec<AgentMessage> {
        let Some(dir) = self.spool_dir(peer_id) else {
            return Vec::new(); // home=None
        };
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => return Vec::new(), // 目录不存在 = 无持久化消息
        };
        let mut msgs = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            match std::fs::read_to_string(&path) {
                Ok(json) => match serde_json::from_str::<AgentMessage>(&json) {
                    Ok(m) => msgs.push(m),
                    Err(e) => tracing::warn!("[b6] parse spool file {:?} failed: {e}", path),
                },
                Err(e) => tracing::warn!("[b6] read spool file {:?} failed: {e}", path),
            }
        }
        msgs
    }

    /// B-6：删 spool 目录下指定 msg_id 的文件（ack 后调）。
    fn spool_delete_files(&self, peer_id: &str, msg_ids: &[String]) {
        let Some(dir) = self.spool_dir(peer_id) else {
            return; // home=None
        };
        let to_ack: HashSet<&str> = msg_ids.iter().map(|s| s.as_str()).collect();
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => return,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            // 文件名 = <msg_id>.json
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if to_ack.contains(stem) {
                    if let Err(e) = std::fs::remove_file(&path) {
                        tracing::warn!("[b6] delete spool file {:?} failed: {e}", path);
                    }
                }
            }
        }
    }

    /// 访问 local 名册（短临界区·不 await）。
    pub fn with_local<R>(&self, f: impl FnOnce(&mut FunctionalAgentRoster) -> R) -> R {
        let mut guard = self.local.lock().expect("local mutex poisoned");
        f(&mut guard)
    }

    /// upsert 一个 peer（新 peer 插入·旧 peer 更新）。
    pub fn upsert_peer(&self, peer: RemotePeer) {
        let mut peers = self.peers.lock().expect("peers mutex poisoned");
        peers.insert(peer.peer_id.clone(), peer);
    }

    /// 标某 peer 离线（心跳超时/显式断开）。
    pub fn mark_peer_offline(&self, peer_id: &str) {
        let mut peers = self.peers.lock().expect("peers mutex poisoned");
        if let Some(p) = peers.get_mut(peer_id) {
            p.state = PeerState::Offline;
        }
    }

    /// 标某 peer 在线（重连成功）。
    pub fn mark_peer_online(&self, peer_id: &str) {
        let mut peers = self.peers.lock().expect("peers mutex poisoned");
        if let Some(p) = peers.get_mut(peer_id) {
            p.state = PeerState::Online;
            p.last_heartbeat = Instant::now();
        }
    }

    /// 取某 peer 的只读视图（clone）。
    pub fn peer(&self, peer_id: &str) -> Option<RemotePeer> {
        self.peers.lock().expect("peers mutex poisoned").get(peer_id).cloned()
    }

    /// 全部 peer（clone）。
    pub fn peers_list(&self) -> Vec<RemotePeer> {
        self.peers.lock().expect("peers mutex poisoned").values().cloned().collect()
    }

    /// 设置本 daemon 所属 fleet_id（注册/绑定 fleet 时调）。
    pub fn set_local_fleet_id(&self, fleet_id: Option<String>) {
        *self.local_fleet_id.lock().expect("fleet_id mutex poisoned") = fleet_id;
    }

    /// 设置本 daemon 所属 organization_id（注册/绑定 org 时调）。
    pub fn set_local_org_id(&self, org_id: Option<String>) {
        *self.local_org_id.lock().expect("org_id mutex poisoned") = org_id;
    }

    /// 取本 daemon 所属 fleet_id。
    pub fn local_fleet_id(&self) -> Option<String> {
        self.local_fleet_id.lock().expect("fleet_id mutex poisoned").clone()
    }

    /// 取本 daemon 所属 organization_id。
    pub fn local_org_id(&self) -> Option<String> {
        self.local_org_id.lock().expect("org_id mutex poisoned").clone()
    }

    /// 订阅 topic（local agent 或 peer_id 都可订阅）。
    pub fn subscribe(&self, topic: &str, subscriber_id: &str) {
        let mut subs = self.subscriptions.lock().expect("subs mutex poisoned");
        subs.entry(topic.to_string()).or_default().insert(subscriber_id.to_string());
    }

    /// 取消订阅。
    pub fn unsubscribe(&self, topic: &str, subscriber_id: &str) {
        let mut subs = self.subscriptions.lock().expect("subs mutex poisoned");
        if let Some(set) = subs.get_mut(topic) {
            set.remove(subscriber_id);
            if set.is_empty() {
                subs.remove(topic);
            }
        }
    }

    /// 路由消息（5 通道语义·local + remote + spool 三路分发）。
    ///
    /// **本层只决策·不真发网络包**：remote 分支只记录 peer_id 到 `remote_delivered`，
    /// 实际 TCP 发送由 B-3 `FleetTcpTransport` 在调用方按 `RoutingOutcome.remote_delivered` 真发。
    /// peer 离线 → 落 spool（内存·B-6 接持久化）。
    pub fn route(&self, msg: AgentMessage) -> RoutingOutcome {
        let mut outcome = RoutingOutcome::default();
        match msg.channel {
            ChannelType::Direct => {
                let Some(rcpt) = msg.recipient_agin.clone() else {
                    outcome.no_recipient = true;
                    return outcome;
                };
                // 1. 先查 local：recipient_agin 命中本机 agent → 投 local
                let local_hit = self.with_local(|local| {
                    local.route(msg.clone()) // FunctionalAgentRoster 内部判 active + Direct 分支
                });
                if local_hit > 0 {
                    outcome.local_delivered = local_hit;
                    return outcome;
                }
                // 2. 再查 peers：recipient_agin 命中某 peer.principal_id → 记 remote_delivered
                let peers = self.peers.lock().expect("peers mutex poisoned");
                for p in peers.values() {
                    if p.principal_id == rcpt {
                        if p.is_online() {
                            outcome.remote_delivered.push(p.peer_id.clone());
                        } else {
                            // peer 离线 → 落 spool
                            self.spool_push(&p.peer_id, msg.clone());
                            outcome.spooled.push(p.peer_id.clone());
                        }
                        return outcome;
                    }
                }
                // 3. 都没命中
                outcome.no_recipient = true;
            }
            ChannelType::Broadcast => {
                // 本机全部活跃 agent（除发送者）
                let local_msg = msg.clone();
                let local_delivered = self.with_local(|local| local.route(local_msg));
                outcome.local_delivered = local_delivered;
                // 全部 online peer（除 peer_id == sender 的 peer）
                let peers = self.peers.lock().expect("peers mutex poisoned");
                for p in peers.values() {
                    if p.is_online() && p.principal_id != msg.sender_agin {
                        outcome.remote_delivered.push(p.peer_id.clone());
                    }
                }
            }
            ChannelType::Topic => {
                let Some(topic) = msg.topic.clone() else {
                    return outcome; // Topic 无 topic 字段 → 0 送达
                };
                let subs = self.subscriptions.lock().expect("subs mutex poisoned");
                let Some(subscribers) = subs.get(&topic) else {
                    return outcome; // 无订阅者 → 0 送达
                };
                // 区分 local 订阅者（id 命中 local roster）与 peer 订阅者（id 命中 peers）
                let local_agents: Vec<String> = {
                    let local = self.local.lock().expect("local mutex poisoned");
                    subscribers.iter()
                        .filter(|sid| local.get(sid).is_some())
                        .cloned()
                        .collect()
                };
                let peer_subs: Vec<String> = {
                    let peers = self.peers.lock().expect("peers mutex poisoned");
                    subscribers.iter()
                        .filter(|sid| peers.values().any(|p| &p.peer_id == *sid))
                        .cloned()
                        .collect()
                };
                // 本机订阅 agent：用 Direct channel 投（FunctionalAgentRoster 的 Topic 分支是广播语义·会重复投递）
                let local_msg = msg.clone();
                let local_delivered = self.with_local(|local| {
                    let mut n = 0;
                    for sub_id in &local_agents {
                        let mut m = local_msg.clone();
                        m.channel = ChannelType::Direct;
                        m.recipient_agin = Some(sub_id.clone());
                        n += local.route(m);
                    }
                    n
                });
                outcome.local_delivered = local_delivered;
                // 订阅 peer：online → remote_delivered；offline → spool
                let peers = self.peers.lock().expect("peers mutex poisoned");
                for sub_id in &peer_subs {
                    if let Some(p) = peers.values().find(|p| &p.peer_id == sub_id) {
                        if p.is_online() {
                            outcome.remote_delivered.push(p.peer_id.clone());
                        } else {
                            self.spool_push(&p.peer_id, msg.clone());
                            outcome.spooled.push(p.peer_id.clone());
                        }
                    }
                }
            }
            ChannelType::Fleet => {
                let local_fleet = self.local_fleet_id();
                // 本机 agent：route 走 Broadcast 语义（除发送者全部活跃 agent）
                // 注：本机 agent 都属同一 daemon → 同 fleet_id；若本 daemon 无 fleet_id 则不投 local
                if local_fleet.is_some() {
                    let local_msg = msg.clone();
                    let local_delivered = self.with_local(|local| local.route(local_msg));
                    outcome.local_delivered = local_delivered;
                }
                // peer：同 fleet_id 的 online peer
                let peers = self.peers.lock().expect("peers mutex poisoned");
                for p in peers.values() {
                    if p.is_online() && p.fleet_id == local_fleet {
                        outcome.remote_delivered.push(p.peer_id.clone());
                    }
                }
            }
            ChannelType::Organization => {
                let local_org = self.local_org_id();
                if local_org.is_some() {
                    let local_msg = msg.clone();
                    let local_delivered = self.with_local(|local| local.route(local_msg));
                    outcome.local_delivered = local_delivered;
                }
                let peers = self.peers.lock().expect("peers mutex poisoned");
                for p in peers.values() {
                    if p.is_online() && p.organization_id == local_org {
                        outcome.remote_delivered.push(p.peer_id.clone());
                    }
                }
            }
        }
        outcome
    }

    /// 按职能派发：先查 local 最闲实例 → 命中返 `DispatchTarget::Local(agent_id)`；
    /// 无 local 实例 → 查 online peer 是否提供该职能 → 命中返 `DispatchTarget::Remote`；
    /// peer 离线 → 返 `DispatchTarget::Spooled`；都没有 → 返 `DispatchTarget::None`。
    ///
    /// **本层只决策**：返回 `DispatchTarget`，调用方（B-3 transport）按 target 真发。
    /// local 命中时本方法已真投 local inbox（FunctionalAgentRoster.route 已执行）。
    pub fn dispatch_to_function(
        &self,
        function: &AgentFunction,
        sender: &str,
        payload: &str,
    ) -> DispatchTarget {
        // 1. local 命中？
        let local_chosen = self.with_local(|local| local.dispatch_to_function(function, sender, payload));
        if let Some(agent_id) = local_chosen {
            return DispatchTarget::Local(agent_id);
        }
        // 2. online peer 提供该职能？
        let peers = self.peers.lock().expect("peers mutex poisoned");
        // 选第一个提供该职能的 online peer（负载均衡后续细化·B-3 gossip 携带 inbox 深度后可优化）
        for p in peers.values() {
            if p.is_online() && p.functions_offered.contains(function) {
                return DispatchTarget::Remote {
                    peer_id: p.peer_id.clone(),
                    agent_id: None, // peer 自己挑实例（peer 的 FunctionalAgentRoster 决定）
                };
            }
        }
        // 3. offline peer 提供该职能？→ 落 spool
        for p in peers.values() {
            if p.state == PeerState::Offline && p.functions_offered.contains(function) {
                let msg = AgentMessage::new_direct(sender, &p.principal_id, payload);
                self.spool_push(&p.peer_id, msg);
                return DispatchTarget::Spooled { peer_id: p.peer_id.clone() };
            }
        }
        // 4. 都没有
        DispatchTarget::None
    }

    /// 取某 peer 的 spool 全部消息（peer 重连后 push 给它）。
    ///
    /// B-6：home=Some 时先读文件（持久化恢复）+ drain 内存·按 message_id 去重合并返回。
    /// 文件保留（不删）·等 [`ack_spool`] 删（at-least-once 语义：peer ack 前文件不删·
    /// 重连后 spool_for 会再读出·保证投递可靠）。
    pub fn spool_for(&self, peer_id: &str) -> Vec<AgentMessage> {
        let mut spool = self.spool.lock().expect("spool mutex poisoned");
        let in_mem: Vec<AgentMessage> = if let Some(queue) = spool.get_mut(peer_id) {
            queue.drain(..).collect()
        } else {
            Vec::new()
        };
        drop(spool);
        // B-6：home=Some 时读文件（重启恢复 + 持久备份）·与内存合并去重。
        let from_files = self.spool_read_files(peer_id);
        if from_files.is_empty() {
            return in_mem;
        }
        // 去重：文件消息 + 内存消息·按 message_id 取唯一。
        let mut seen: HashSet<String> = HashSet::new();
        let mut merged = Vec::new();
        for m in from_files.into_iter().chain(in_mem) {
            if seen.insert(m.message_id.clone()) {
                merged.push(m);
            }
        }
        merged
    }

    /// 确认某 peer 的某些消息已送达（peer ack 后调·从 spool 删）。
    ///
    /// B-6：home=Some 时删对应文件；内存队列由 `spool_for` 已 drain·这里只删文件。
    /// at-least-once：只有 peer 真正 ack 后才删文件·保证投递可靠。
    pub fn ack_spool(&self, peer_id: &str, msg_ids: &[String]) {
        if msg_ids.is_empty() {
            return;
        }
        // 内存残留（spool_for 未 drain 干净的部分 ack 场景）。
        let mut spool = self.spool.lock().expect("spool mutex poisoned");
        if let Some(queue) = spool.get_mut(peer_id) {
            let to_ack: HashSet<&str> = msg_ids.iter().map(|s| s.as_str()).collect();
            queue.retain(|m| !to_ack.contains(m.message_id.as_str()));
        }
        drop(spool);
        // B-6：删文件。
        self.spool_delete_files(peer_id, msg_ids);
    }

    /// 某 peer 的 spool 消息数（内存队列长度·不含文件）。
    ///
    /// 注：文件消息不计入（重启后内存空但文件有消息·spool_len 返 0 但 spool_for 能读出）。
    /// 用 [`spool_total`] 查内存+文件总数。
    pub fn spool_len(&self, peer_id: &str) -> usize {
        self.spool.lock().expect("spool mutex poisoned")
            .get(peer_id)
            .map(|q| q.len())
            .unwrap_or(0)
    }

    /// B-6：某 peer 的 spool 总数（内存 + 文件·按 message_id 去重）。
    pub fn spool_total(&self, peer_id: &str) -> usize {
        let mut seen: HashSet<String> = HashSet::new();
        let mut spool = self.spool.lock().expect("spool mutex poisoned");
        if let Some(queue) = spool.get(peer_id) {
            for m in queue.iter() {
                seen.insert(m.message_id.clone());
            }
        }
        drop(spool);
        for m in self.spool_read_files(peer_id) {
            seen.insert(m.message_id);
        }
        seen.len()
    }

    /// 内部：push 消息到某 peer 的 spool 队列。
    ///
    /// B-6：home=Some 时同时写文件 `home/fleet/spool/<peer_id>/<msg_id>.json`。
    fn spool_push(&self, peer_id: &str, msg: AgentMessage) {
        // 先写文件（持久化优先·防内存丢）·再写内存。
        self.spool_write_file(peer_id, &msg);
        let mut spool = self.spool.lock().expect("spool mutex poisoned");
        spool.entry(peer_id.to_string()).or_default().push_back(msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_comm::AgentMessage;
    use crate::persona::AgentPersona;

    fn make_peer(peer_id: &str, principal_id: &str, port: u16, functions: Vec<AgentFunction>) -> RemotePeer {
        RemotePeer {
            peer_id: peer_id.to_string(),
            principal_id: principal_id.to_string(),
            listen_addr: format!("127.0.0.1:{port}").parse().unwrap(),
            fleet_id: Some("fleet-1".to_string()),
            organization_id: Some("org-1".to_string()),
            functions_offered: functions.into_iter().collect(),
            last_heartbeat: Instant::now(),
            state: PeerState::Online,
        }
    }

    #[test]
    fn upsert_and_list_peers() {
        let roster = FleetRoster::default();
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![AgentFunction::Finance]));
        roster.upsert_peer(make_peer("peer-b", "agent:b", 18002, vec![AgentFunction::CustomerService]));
        assert_eq!(roster.peers_list().len(), 2);
        assert_eq!(roster.peer("peer-a").unwrap().principal_id, "agent:a");
    }

    #[test]
    fn mark_peer_offline_then_online() {
        let roster = FleetRoster::default();
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![]));
        roster.mark_peer_offline("peer-a");
        assert_eq!(roster.peer("peer-a").unwrap().state, PeerState::Offline);
        roster.mark_peer_online("peer-a");
        assert_eq!(roster.peer("peer-a").unwrap().state, PeerState::Online);
    }

    #[test]
    fn route_direct_to_local_agent() {
        let roster = FleetRoster::default();
        let agent_id = roster.with_local(|local| {
            local.spawn(AgentFunction::Finance, AgentPersona::default())
        });
        let msg = AgentMessage::new_direct("sender", &agent_id, "hi");
        let outcome = roster.route(msg);
        assert_eq!(outcome.local_delivered, 1);
        assert!(outcome.remote_delivered.is_empty());
        assert!(!outcome.no_recipient);
    }

    #[test]
    fn route_direct_to_online_peer() {
        let roster = FleetRoster::default();
        roster.upsert_peer(make_peer("peer-a", "agent:remote-a", 18001, vec![]));
        let msg = AgentMessage::new_direct("sender", "agent:remote-a", "hi");
        let outcome = roster.route(msg);
        assert_eq!(outcome.local_delivered, 0);
        assert_eq!(outcome.remote_delivered, vec!["peer-a".to_string()]);
    }

    #[test]
    fn route_direct_to_offline_peer_spooled() {
        let roster = FleetRoster::default();
        roster.upsert_peer(make_peer("peer-a", "agent:remote-a", 18001, vec![]));
        roster.mark_peer_offline("peer-a");
        let msg = AgentMessage::new_direct("sender", "agent:remote-a", "hi");
        let outcome = roster.route(msg);
        assert_eq!(outcome.spooled, vec!["peer-a".to_string()]);
        assert_eq!(roster.spool_len("peer-a"), 1);
    }

    #[test]
    fn route_broadcast_to_all_online_peers_and_local() {
        let roster = FleetRoster::default();
        roster.with_local(|local| {
            local.spawn(AgentFunction::Operations, AgentPersona::default());
        });
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![]));
        roster.upsert_peer(make_peer("peer-b", "agent:b", 18002, vec![]));
        let msg = AgentMessage {
            channel: ChannelType::Broadcast,
            sender_agin: "sender".to_string(),
            recipient_agin: None,
            topic: None,
            ..AgentMessage::new_direct("sender", "dummy", "broadcast")
        };
        let outcome = roster.route(msg);
        assert_eq!(outcome.local_delivered, 1); // 1 local agent (excluding sender)
        assert_eq!(outcome.remote_delivered.len(), 2); // 2 online peers
    }

    #[test]
    fn dispatch_to_function_prefers_local() {
        let roster = FleetRoster::default();
        let agent_id = roster.with_local(|local| {
            local.spawn(AgentFunction::Finance, AgentPersona::default())
        });
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![AgentFunction::Finance]));
        let target = roster.dispatch_to_function(&AgentFunction::Finance, "sender", "task");
        match target {
            DispatchTarget::Local(id) => assert_eq!(id, agent_id),
            other => panic!("expected Local, got {other:?}"),
        }
    }

    #[test]
    fn dispatch_to_function_falls_back_to_remote() {
        let roster = FleetRoster::default();
        // local 无 Finance 实例
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![AgentFunction::Finance]));
        let target = roster.dispatch_to_function(&AgentFunction::Finance, "sender", "task");
        match target {
            DispatchTarget::Remote { peer_id, agent_id } => {
                assert_eq!(peer_id, "peer-a");
                assert_eq!(agent_id, None);
            }
            other => panic!("expected Remote, got {other:?}"),
        }
    }

    #[test]
    fn dispatch_to_function_spools_for_offline_peer() {
        let roster = FleetRoster::default();
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![AgentFunction::Finance]));
        roster.mark_peer_offline("peer-a");
        let target = roster.dispatch_to_function(&AgentFunction::Finance, "sender", "task");
        match target {
            DispatchTarget::Spooled { peer_id } => assert_eq!(peer_id, "peer-a"),
            other => panic!("expected Spooled, got {other:?}"),
        }
        assert_eq!(roster.spool_len("peer-a"), 1);
    }

    #[test]
    fn dispatch_to_function_returns_none_when_no_provider() {
        let roster = FleetRoster::default();
        let target = roster.dispatch_to_function(&AgentFunction::Finance, "sender", "task");
        assert!(matches!(target, DispatchTarget::None));
    }

    #[test]
    fn spool_for_drains_queue() {
        let roster = FleetRoster::default();
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![AgentFunction::Finance]));
        roster.mark_peer_offline("peer-a");
        roster.dispatch_to_function(&AgentFunction::Finance, "sender", "task1");
        roster.dispatch_to_function(&AgentFunction::Finance, "sender", "task2");
        assert_eq!(roster.spool_len("peer-a"), 2);
        let drained = roster.spool_for("peer-a");
        assert_eq!(drained.len(), 2);
        assert_eq!(roster.spool_len("peer-a"), 0);
    }

    #[test]
    fn ack_spool_removes_specific_messages() {
        let roster = FleetRoster::default();
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![AgentFunction::Finance]));
        roster.mark_peer_offline("peer-a");
        roster.dispatch_to_function(&AgentFunction::Finance, "sender", "task1");
        let drained = roster.spool_for("peer-a");
        // 重新 push（模拟部分 ack 场景）
        for m in drained {
            roster.spool_push("peer-a", m);
        }
        let all = roster.spool_for("peer-a");
        let msg_id = all[0].message_id.clone();
        for m in all {
            roster.spool_push("peer-a", m);
        }
        roster.ack_spool("peer-a", &[msg_id.clone()]);
        let remaining = roster.spool_for("peer-a");
        assert!(!remaining.iter().any(|m| m.message_id == msg_id));
    }

    #[test]
    fn topic_route_filters_by_subscribers() {
        let roster = FleetRoster::default();
        let sub_id = roster.with_local(|local| {
            local.spawn(AgentFunction::CustomerService, AgentPersona::default())
        });
        roster.subscribe("support.tickets", &sub_id);
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![]));
        roster.subscribe("support.tickets", "peer-a");
        let msg = AgentMessage {
            channel: ChannelType::Topic,
            sender_agin: "sender".to_string(),
            recipient_agin: None,
            topic: Some("support.tickets".to_string()),
            ..AgentMessage::new_direct("sender", "dummy", "ticket")
        };
        let outcome = roster.route(msg);
        assert_eq!(outcome.local_delivered, 1);
        assert_eq!(outcome.remote_delivered, vec!["peer-a".to_string()]);
    }

    #[test]
    fn fleet_route_filters_by_fleet_id() {
        let roster = FleetRoster::default();
        roster.set_local_fleet_id(Some("fleet-1".to_string()));
        roster.with_local(|local| {
            local.spawn(AgentFunction::Operations, AgentPersona::default());
        });
        // peer-a 在 fleet-1（同 fleet）
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![]));
        // peer-b 在 fleet-2（不同 fleet → 不应收到）
        let mut peer_b = make_peer("peer-b", "agent:b", 18002, vec![]);
        peer_b.fleet_id = Some("fleet-2".to_string());
        roster.upsert_peer(peer_b);
        let msg = AgentMessage {
            channel: ChannelType::Fleet,
            sender_agin: "sender".to_string(),
            recipient_agin: None,
            topic: None,
            ..AgentMessage::new_direct("sender", "dummy", "fleet-msg")
        };
        let outcome = roster.route(msg);
        assert_eq!(outcome.local_delivered, 1);
        assert_eq!(outcome.remote_delivered, vec!["peer-a".to_string()]);
    }

    #[test]
    fn organization_route_filters_by_org_id() {
        // B-4：Organization 通道按 organization_id 过滤（同 org 收·不同 org 不收）。
        let roster = FleetRoster::default();
        roster.set_local_org_id(Some("org-1".to_string()));
        roster.with_local(|local| {
            local.spawn(AgentFunction::Operations, AgentPersona::default());
        });
        // peer-a 在 org-1（同 org·make_peer 默认 org_id=org-1）
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![]));
        // peer-b 在 org-2（不同 org → 不应收到）
        let mut peer_b = make_peer("peer-b", "agent:b", 18002, vec![]);
        peer_b.organization_id = Some("org-2".to_string());
        roster.upsert_peer(peer_b);
        let msg = AgentMessage {
            channel: ChannelType::Organization,
            sender_agin: "sender".to_string(),
            recipient_agin: None,
            topic: None,
            ..AgentMessage::new_direct("sender", "dummy", "org-msg")
        };
        let outcome = roster.route(msg);
        assert_eq!(outcome.local_delivered, 1);
        assert_eq!(outcome.remote_delivered, vec!["peer-a".to_string()]);
    }

    #[test]
    fn organization_route_excludes_local_when_no_org_id() {
        // 本 daemon 未设 organization_id → Organization 通道不投 local（避免误投跨 org）。
        let roster = FleetRoster::default();
        roster.with_local(|local| {
            local.spawn(AgentFunction::Operations, AgentPersona::default());
        });
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![]));
        let msg = AgentMessage {
            channel: ChannelType::Organization,
            sender_agin: "sender".to_string(),
            recipient_agin: None,
            topic: None,
            ..AgentMessage::new_direct("sender", "dummy", "org-msg")
        };
        let outcome = roster.route(msg);
        assert_eq!(outcome.local_delivered, 0); // 本机无 org_id → 不投
        // peer-a 的 org_id=org-1·本机 local_org_id=None → 不匹配 → 不投 peer
        assert!(outcome.remote_delivered.is_empty());
    }

    // ─── B-6 离线收件 + 心跳持久化测试 ────────────────────────────────────────

    /// B-6：peer offline 时发消息 → 落内存 + 落文件。
    #[test]
    fn b6_offline_spool_writes_to_file() {
        let tmp = tempfile::tempdir().unwrap();
        let roster = FleetRoster::new_with_home(
            FunctionalAgentRoster::new(),
            tmp.path().to_path_buf(),
        );
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![AgentFunction::Finance]));
        roster.mark_peer_offline("peer-a");

        // dispatch 到 offline peer → 落 spool（内存 + 文件）。
        roster.dispatch_to_function(&AgentFunction::Finance, "sender", "task-1");

        // 内存有 1 条。
        assert_eq!(roster.spool_len("peer-a"), 1);
        // 文件也有 1 条（spool_total 去重计数）。
        assert_eq!(roster.spool_total("peer-a"), 1);
        // 文件实际存在。
        let spool_dir = tmp.path().join("fleet").join("spool").join("peer-a");
        let files: Vec<_> = std::fs::read_dir(&spool_dir).unwrap().collect();
        assert_eq!(files.len(), 1);
    }

    /// B-6：重启后（新建 FleetRoster with same home）→ spool 从文件恢复。
    #[test]
    fn b6_spool_recovers_from_file_after_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().to_path_buf();

        // 第一个 roster：peer offline → 落 spool 2 条 → "重启"（drop）。
        {
            let roster = FleetRoster::new_with_home(FunctionalAgentRoster::new(), home.clone());
            roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![AgentFunction::Finance]));
            roster.mark_peer_offline("peer-a");
            roster.dispatch_to_function(&AgentFunction::Finance, "sender", "task-1");
            roster.dispatch_to_function(&AgentFunction::Finance, "sender", "task-2");
            assert_eq!(roster.spool_total("peer-a"), 2);
        } // roster drop = 模拟重启

        // 第二个 roster（同 home）：内存空，但 spool_for 从文件恢复 2 条。
        let roster2 = FleetRoster::new_with_home(FunctionalAgentRoster::new(), home);
        assert_eq!(roster2.spool_len("peer-a"), 0); // 内存空
        let recovered = roster2.spool_for("peer-a");
        assert_eq!(recovered.len(), 2); // 文件恢复 2 条
        // payload 应含 task-1 和 task-2。
        let payloads: Vec<&str> = recovered.iter().map(|m| m.payload.as_str()).collect();
        assert!(payloads.contains(&"task-1"));
        assert!(payloads.contains(&"task-2"));
    }

    /// B-6：重连后 spool_for 推送全部 + ack_spool 清空文件。
    #[test]
    fn b6_reconnect_push_and_ack_clears_files() {
        let tmp = tempfile::tempdir().unwrap();
        let roster = FleetRoster::new_with_home(
            FunctionalAgentRoster::new(),
            tmp.path().to_path_buf(),
        );
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![AgentFunction::Finance]));
        roster.mark_peer_offline("peer-a");

        // 落 3 条 spool。
        roster.dispatch_to_function(&AgentFunction::Finance, "sender", "t1");
        roster.dispatch_to_function(&AgentFunction::Finance, "sender", "t2");
        roster.dispatch_to_function(&AgentFunction::Finance, "sender", "t3");
        assert_eq!(roster.spool_total("peer-a"), 3);

        // 模拟 peer 重连 → spool_for 推送全部。
        let pushed = roster.spool_for("peer-a");
        assert_eq!(pushed.len(), 3);

        // peer ack 全部 → ack_spool 删文件。
        let msg_ids: Vec<String> = pushed.iter().map(|m| m.message_id.clone()).collect();
        roster.ack_spool("peer-a", &msg_ids);

        // 文件应全部删除。
        let spool_dir = tmp.path().join("fleet").join("spool").join("peer-a");
        let files: Vec<_> = std::fs::read_dir(&spool_dir).unwrap_or_else(|_| {
            std::fs::create_dir_all(&spool_dir).unwrap();
            std::fs::read_dir(&spool_dir).unwrap()
        }).collect();
        assert_eq!(files.len(), 0, "all spool files should be deleted after ack");
        // spool_total 也应为 0。
        assert_eq!(roster.spool_total("peer-a"), 0);
    }

    /// B-6：部分 ack → 只删 ack 的文件·其余保留。
    #[test]
    fn b6_partial_ack_keeps_unacked_files() {
        let tmp = tempfile::tempdir().unwrap();
        let roster = FleetRoster::new_with_home(
            FunctionalAgentRoster::new(),
            tmp.path().to_path_buf(),
        );
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![AgentFunction::Finance]));
        roster.mark_peer_offline("peer-a");

        roster.dispatch_to_function(&AgentFunction::Finance, "sender", "t1");
        roster.dispatch_to_function(&AgentFunction::Finance, "sender", "t2");

        let pushed = roster.spool_for("peer-a");
        assert_eq!(pushed.len(), 2);

        // 只 ack 第一条。
        let first_id = pushed[0].message_id.clone();
        roster.ack_spool("peer-a", &[first_id]);

        // 应剩 1 个文件（第二条未 ack）。
        let spool_dir = tmp.path().join("fleet").join("spool").join("peer-a");
        let files: Vec<_> = std::fs::read_dir(&spool_dir).unwrap().collect();
        assert_eq!(files.len(), 1);
        // spool_total 也应为 1。
        assert_eq!(roster.spool_total("peer-a"), 1);
    }

    /// B-6：home=None（纯内存）时 spool 不写文件·行为与 B-1 一致。
    #[test]
    fn b6_no_home_stays_in_memory_only() {
        let roster = FleetRoster::default();
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![AgentFunction::Finance]));
        roster.mark_peer_offline("peer-a");

        roster.dispatch_to_function(&AgentFunction::Finance, "sender", "t1");
        assert_eq!(roster.spool_len("peer-a"), 1);
        assert_eq!(roster.spool_total("peer-a"), 1); // 内存 1·文件 0

        let pushed = roster.spool_for("peer-a");
        assert_eq!(pushed.len(), 1);
        // home=None → ack_spool 无文件可删·但不 panic。
        let ids: Vec<String> = pushed.iter().map(|m| m.message_id.clone()).collect();
        roster.ack_spool("peer-a", &ids);
        assert_eq!(roster.spool_total("peer-a"), 0);
    }

    /// B-6：心跳超时 → mark_peer_offline → 后续消息落 spool 不尝试 remote。
    #[test]
    fn b6_heartbeat_timeout_marks_offline_and_spools() {
        let tmp = tempfile::tempdir().unwrap();
        let roster = FleetRoster::new_with_home(
            FunctionalAgentRoster::new(),
            tmp.path().to_path_buf(),
        );
        roster.upsert_peer(make_peer("peer-a", "agent:a", 18001, vec![AgentFunction::Finance]));
        // peer-a 初始 online。
        assert_eq!(roster.peer("peer-a").unwrap().state, PeerState::Online);

        // 模拟心跳超时 → mark offline（B-3 heartbeat_tick 返 expired → 调 mark_peer_offline）。
        roster.mark_peer_offline("peer-a");
        assert_eq!(roster.peer("peer-a").unwrap().state, PeerState::Offline);

        // dispatch 到 offline peer → 落 spool（不尝试 remote send）。
        let target = roster.dispatch_to_function(&AgentFunction::Finance, "sender", "task");
        assert!(matches!(target, DispatchTarget::Spooled { .. }));
        assert_eq!(roster.spool_total("peer-a"), 1);
    }
}
