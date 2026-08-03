//! Background panel polling (M2) — 数据常活、刷新按钮全灭、差分渲染零闪烁。
//!
//! 纪律：
//! - E-9：探测（子进程/DBus）永不在 UI 线程跑 → 每目标一个 worker 线程。
//! - 零抖动：worker 结果回 UI 后先 PartialEq 比对，不等才换缓存并重绘（在 main 侧落地）。
//! - 卡死防护：worker 超过 dead_after 无响应 → 换生（旧线程在探测返回后因控制通道断开自灭，泄漏有界）。

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::host;

/// 可轮询目标（粒度 ≈ 一个面板缓存槽）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PollTarget {
    SysInfo,
    Network,
    WifiList,
    Bluetooth,
    Display,
    Sound,
    Power,
    Appearance,
    DateTime,
    Region,
    InputMethod,
    Keyboard,
    Pointer,
    Users,
    Ota,
}

impl PollTarget {
    /// 基准间隔（成功路径）；失败由 next_wait 退避。
    pub fn interval(self) -> Duration {
        let s = match self {
            // 音量/静音可被系统侧改动，要跟手
            Self::Sound => 2,
            // OTA 进度跟随既有 2s 纪律（失败退避 8s，E-9）
            Self::Ota => 2,
            // 网络态 / IME 引擎态
            Self::Network | Self::InputMethod => 3,
            Self::Bluetooth => 5,
            // xrandr 与 Wi-Fi 扫描较贵
            Self::Display | Self::WifiList | Self::Power | Self::Appearance => 10,
            // 慢变量
            Self::SysInfo
            | Self::DateTime
            | Self::Region
            | Self::Keyboard
            | Self::Pointer
            | Self::Users => 30,
        };
        Duration::from_secs(s)
    }

    /// 在 worker 线程执行一次探测（允许阻塞）。
    fn probe(self) -> PollPayload {
        match self {
            Self::SysInfo => PollPayload::SysInfo(host::probe_sysinfo().map_err(|e| e.message)),
            Self::Network => {
                PollPayload::Network(host::probe_network().map_err(|e| e.message))
            }
            Self::WifiList => {
                PollPayload::WifiList(host::probe_wifi_list().map_err(|e| e.message))
            }
            Self::Bluetooth => {
                PollPayload::Bluetooth(host::probe_bluetooth().map_err(|e| e.message))
            }
            Self::Display => PollPayload::Display(host::probe_display().map_err(|e| e.message)),
            Self::Sound => PollPayload::Sound(host::probe_sound().map_err(|e| e.message)),
            Self::Power => PollPayload::Power(host::probe_power().map_err(|e| e.message)),
            Self::Appearance => {
                PollPayload::Appearance(host::probe_appearance().map_err(|e| e.message))
            }
            Self::DateTime => {
                PollPayload::DateTime(host::probe_datetime().map_err(|e| e.message))
            }
            Self::Region => PollPayload::Region(
                host::probe_locale().map_err(|e| e.message),
                host::list_system_locales(),
            ),
            Self::InputMethod => {
                PollPayload::InputMethod(host::probe_input_method().map_err(|e| e.message))
            }
            Self::Keyboard => {
                PollPayload::Keyboard(host::probe_keyboard().map_err(|e| e.message))
            }
            Self::Pointer => PollPayload::Pointer(host::probe_pointer().map_err(|e| e.message)),
            Self::Users => PollPayload::Users(host::probe_users().map_err(|e| e.message)),
            // Value → 原始 JSON 串；interpret 纯函数留在 UI 侧（ota_logic 纪律）。
            Self::Ota => PollPayload::Ota(host::dbus_get_status().map(|v| v.to_string())),
        }
    }
}

/// 一次探测的回包。
#[derive(Debug)]
pub struct PollResult {
    pub target: PollTarget,
    pub payload: PollPayload,
}

#[derive(Debug)]
pub enum PollPayload {
    SysInfo(Result<host::SysInfo, String>),
    Network(Result<host::NetworkState, String>),
    WifiList(Result<Vec<host::WifiAccessPoint>, String>),
    Bluetooth(Result<host::BluetoothState, String>),
    Display(Result<host::DisplayState, String>),
    Sound(Result<host::SoundState, String>),
    Power(Result<host::PowerState, String>),
    Appearance(Result<host::AppearanceState, String>),
    DateTime(Result<host::DateTimeState, String>),
    Region(Result<host::LocaleState, String>, Vec<String>),
    InputMethod(Result<host::InputMethodState, String>),
    Keyboard(Result<host::KeyboardState, String>),
    Pointer(Result<host::PointerState, String>),
    Users(Result<host::UsersState, String>),
    /// OTA 原始 status JSON；interpret 纯函数留在 UI 侧（ota_logic 纪律）。
    Ota(Result<String, String>),
}

impl PollPayload {
    fn is_err(&self) -> bool {
        match self {
            Self::SysInfo(r) => r.is_err(),
            Self::Network(r) => r.is_err(),
            Self::WifiList(r) => r.is_err(),
            Self::Bluetooth(r) => r.is_err(),
            Self::Display(r) => r.is_err(),
            Self::Sound(r) => r.is_err(),
            Self::Power(r) => r.is_err(),
            Self::Appearance(r) => r.is_err(),
            Self::DateTime(r) => r.is_err(),
            Self::Region(r, _) => r.is_err(),
            Self::InputMethod(r) => r.is_err(),
            Self::Keyboard(r) => r.is_err(),
            Self::Pointer(r) => r.is_err(),
            Self::Users(r) => r.is_err(),
            Self::Ota(r) => r.is_err(),
        }
    }
}

/// 失败退避：≥8s（E-9 语义；基准更长的目标保持基准）。
pub fn next_wait(base: Duration, failed: bool) -> Duration {
    if failed {
        base.max(Duration::from_secs(8))
    } else {
        base
    }
}

/// worker 判死阈值：3×基准，钳 [10s, 90s]（给 xrandr/NM 抖动留余量）。
pub fn dead_after(base: Duration) -> Duration {
    base.mul_f32(3.0).clamp(Duration::from_secs(10), Duration::from_secs(90))
}

/// 纯判定：last 活动距今超过阈值即视为卡死。
pub fn worker_dead(last_activity: Instant, now: Instant, base: Duration) -> bool {
    now.duration_since(last_activity) > dead_after(base)
}

enum Ctrl {
    /// 立刻重采一次（apply 联动 / 切页首采）。
    Kick,
}

struct WorkerHandle {
    ctrl: Sender<Ctrl>,
    last_activity: Instant,
    base: Duration,
}

/// 轮询调度器：按页激活目标集合，worker 按需起停换生。
pub struct Poller {
    resp_tx: Sender<PollResult>,
    resp_rx: Receiver<PollResult>,
    workers: HashMap<PollTarget, WorkerHandle>,
    /// 唤醒 egui 事件循环（worker 回包后请求一帧；内容没变则画面零变化）。
    repaint: egui::Context,
}

impl Poller {
    pub fn new(repaint: egui::Context) -> Self {
        let (resp_tx, resp_rx) = channel();
        Self {
            resp_tx,
            resp_rx,
            workers: HashMap::new(),
            repaint,
        }
    }

    fn spawn(&mut self, target: PollTarget) {
        let (ctrl_tx, ctrl_rx) = channel::<Ctrl>();
        let resp_tx = self.resp_tx.clone();
        let ctx = self.repaint.clone();
        let base = target.interval();
        thread::Builder::new()
            .name(format!("settings-poll-{target:?}"))
            .spawn(move || {
                loop {
                    // 先采后等：spawn=首采，Kick=即刻重采
                    let payload = target.probe();
                    let failed = payload.is_err();
                    if resp_tx.send(PollResult { target, payload }).is_err() {
                        return; // UI 已走
                    }
                    ctx.request_repaint();
                    match ctrl_rx.recv_timeout(next_wait(base, failed)) {
                        Ok(Ctrl::Kick) => {
                            // 合并连发 Kick，一次采完即可
                            while ctrl_rx.try_recv().is_ok() {}
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
            })
            .expect("spawn settings-poll worker");
        self.workers.insert(
            target,
            WorkerHandle {
                ctrl: ctrl_tx,
                last_activity: Instant::now(),
                base,
            },
        );
    }

    /// 切页激活：启动缺失目标（即刻首采），停掉不再需要的 worker。
    pub fn set_active(&mut self, targets: &[PollTarget]) {
        self.workers.retain(|t, h| {
            if targets.contains(t) {
                true
            } else {
                drop(h.ctrl.send(Ctrl::Kick)); // 无-op，显式表达不用 Kick 停
                false // drop sender → worker 探测返回后 Detected-Disconnected 自灭
            }
        });
        for &t in targets {
            if !self.workers.contains_key(&t) {
                self.spawn(t);
            }
        }
    }

    /// apply 后即刻重采（若 worker 活着）。
    pub fn kick(&mut self, target: PollTarget) {
        if let Some(h) = self.workers.get_mut(&target) {
            if h.ctrl.send(Ctrl::Kick).is_ok() {
                h.last_activity = Instant::now();
            }
        }
    }

    /// 每帧开头调用：收干回包 + 换生死 worker。只返回当前仍激活目标的结果。
    pub fn drain(&mut self) -> Vec<PollResult> {
        let now = Instant::now();
        let mut out = Vec::new();
        while let Ok(r) = self.resp_rx.try_recv() {
            if let Some(h) = self.workers.get_mut(&r.target) {
                h.last_activity = now;
                out.push(r);
            }
            // 非激活目标的迟到包直接丢弃
        }
        let dead: Vec<PollTarget> = self
            .workers
            .iter()
            .filter(|(_, h)| worker_dead(h.last_activity, now, h.base))
            .map(|(t, _)| *t)
            .collect();
        for t in dead {
            // drop 旧 handle（旧线程探测返回后自灭）→ 换生并即刻首采
            self.workers.remove(&t);
            self.spawn(t);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_wait_backs_off_on_failure() {
        // E-9：2s 基准失败 → 8s
        assert_eq!(next_wait(Duration::from_secs(2), true), Duration::from_secs(8));
        // 成功保持基准
        assert_eq!(next_wait(Duration::from_secs(2), false), Duration::from_secs(2));
        // 长基准失败不退化为 8s
        assert_eq!(next_wait(Duration::from_secs(30), true), Duration::from_secs(30));
    }

    #[test]
    fn dead_after_is_three_x_clamped() {
        assert_eq!(dead_after(Duration::from_secs(2)), Duration::from_secs(10)); // 3×2=6 → 钳到 10
        assert_eq!(dead_after(Duration::from_secs(10)), Duration::from_secs(30));
        assert_eq!(dead_after(Duration::from_secs(30)), Duration::from_secs(90));
    }

    #[test]
    fn worker_dead_threshold() {
        let t0 = Instant::now();
        assert!(!worker_dead(t0, t0 + Duration::from_secs(5), Duration::from_secs(3)));
        assert!(worker_dead(t0, t0 + Duration::from_secs(11), Duration::from_secs(3)));
    }
}
