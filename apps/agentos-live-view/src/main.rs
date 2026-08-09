//! AgentOS Live View — native main viewport (eframe + egui + OpenGL/glow).
//!
//! Same UI stack as `agentos-settings`. Renders scene-graph nodes with **native
//! widgets** (egui Grid / Labels). Zero HTML, Zero WebView, Zero browser.
//!
//! Runtime proof: process maps libGLX_mesa; ldd has no webkit/gtk/electron.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{
    self, Align, Color32, ColorImage, FontData, FontDefinitions, FontFamily, Frame, Layout, Margin,
    RichText, Rounding, Sense, Stroke, TextureHandle, TextureOptions, Vec2,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

const ENGINE_ID: &str = "eframe/egui/glow · OpenGL · NO WebView · NO HTML";

/// Product UI language for Live View chrome (menus/status). Scene content stays agent data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UiLang {
    Zh,
    En,
}

fn ui_lang_from_env() -> UiLang {
    ui_lang_from_locale_tags(&[
        &std::env::var("LANGUAGE").unwrap_or_default(),
        &std::env::var("LANG").unwrap_or_default(),
        &std::env::var("LC_ALL").unwrap_or_default(),
        &std::env::var("LC_MESSAGES").unwrap_or_default(),
    ])
}

/// Pure: resolve chrome language from locale tags (first matching segment).
fn ui_lang_from_locale_tags(tags: &[&str]) -> UiLang {
    for raw in tags {
        let t = raw.trim().trim_matches('\'').to_ascii_lowercase();
        if t.is_empty() {
            continue;
        }
        let first = t.split(':').next().unwrap_or(&t);
        let base = first
            .split(|c| c == '.' || c == '@')
            .next()
            .unwrap_or(first);
        if base == "c" || base == "posix" {
            return UiLang::En;
        }
        if base.starts_with("zh") {
            return UiLang::Zh;
        }
        if base.starts_with("en") {
            return UiLang::En;
        }
    }
    UiLang::En
}

fn tr(lang: UiLang, zh: &str, en: &str) -> String {
    match lang {
        UiLang::Zh => zh.to_string(),
        UiLang::En => en.to_string(),
    }
}

// Desktop-native palette (not the old web mock)
const BG: Color32 = Color32::from_rgb(0x1E, 0x1F, 0x22);
const PANEL: Color32 = Color32::from_rgb(0x2B, 0x2D, 0x31);
const PANEL2: Color32 = Color32::from_rgb(0x25, 0x27, 0x2B);
const TEXT: Color32 = Color32::from_rgb(0xF0, 0xF0, 0xF0);
const MUTED: Color32 = Color32::from_rgb(0xA0, 0xA4, 0xAA);
const ACCENT: Color32 = Color32::from_rgb(0x3D, 0xF5, 0x9A);
const LINE: Color32 = Color32::from_rgb(0x3A, 0x3D, 0x44);
const ERR: Color32 = Color32::from_rgb(0xF0, 0x71, 0x78);
// egui Color32::from_rgba_unmultiplied is not const on 0.29 — runtime via fn
fn sel_color() -> Color32 {
    Color32::from_rgba_unmultiplied(0x3D, 0xF5, 0x9A, 48)
}
const HOVER: Color32 = Color32::from_rgb(0x34, 0x38, 0x3E);

const POLL_MS: u64 = 200;
const HEARTBEAT_MS: u64 = 2000;

fn default_api_base() -> String {
    std::env::var("AGENTX_API_BASE").unwrap_or_else(|_| "http://127.0.0.1:18086".into())
}

#[derive(Debug, Clone, Deserialize)]
struct ActiveResponse {
    ok: Option<bool>,
    scene_id: Option<String>,
    rev: Option<u64>,
    updated_at: Option<u64>,
    #[allow(dead_code)]
    viewport_attached: Option<bool>,
    graph: Option<SceneGraph>,
    error: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct SceneGraph {
    #[serde(default)]
    schema: String,
    #[serde(default)]
    scene_id: String,
    #[serde(default)]
    rev: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    task_id: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    layout: String,
    #[serde(default)]
    root: Node,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct Node {
    #[serde(default)]
    id: String,
    #[serde(rename = "type", default)]
    node_type: String,
    #[serde(default)]
    #[allow(dead_code)]
    slot: Option<String>,
    #[serde(default)]
    props: Option<Value>,
    #[serde(default)]
    children: Vec<Node>,
}

#[derive(Debug, Clone)]
enum PollMsg {
    Snapshot {
        scene_id: String,
        rev: u64,
        updated_at: u64,
        graph: SceneGraph,
        latency_ms: u64,
    },
    Error { msg: String, latency_ms: u64 },
}

/// In-viewport video session (path-keyed). Play advances position; frames via ffmpeg.
#[derive(Debug, Clone)]
struct VideoSession {
    playing: bool,
    position_secs: f64,
    duration_secs: f64,
    last_tick: Instant,
    /// Wall-clock when last frame was extracted (throttle).
    last_frame_extract: Instant,
    /// Position used for the cached frame.
    frame_at_secs: f64,
    frame_cache_key: String,
}

impl VideoSession {
    fn new(duration_secs: f64) -> Self {
        let now = Instant::now();
        let duration_secs = duration_secs.max(0.0);
        // Promo/screen-record clips often open on blank/chrome; start 1s in for a usable poster.
        let position_secs = if duration_secs > 3.0 { 1.0 } else { 0.0 };
        Self {
            playing: false,
            position_secs,
            duration_secs,
            last_tick: now,
            last_frame_extract: now - Duration::from_secs(10),
            frame_at_secs: -1.0,
            frame_cache_key: String::new(),
        }
    }

    /// Advance clock when playing. Returns new position.
    fn tick(&mut self) -> f64 {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f64();
        self.last_tick = now;
        if self.playing && self.duration_secs > 0.0 {
            self.position_secs =
                (self.position_secs + dt).clamp(0.0, self.duration_secs.max(0.001));
            if self.position_secs >= self.duration_secs {
                self.playing = false;
            }
        }
        self.position_secs
    }
}

struct LiveViewApp {
    api_base: String,
    rx: Receiver<PollMsg>,
    tx_interact: Sender<Value>,
    scene_id: String,
    rev: u64,
    updated_at: u64,
    graph: SceneGraph,
    connected: bool,
    last_error: Option<String>,
    selected_row: Option<String>,
    latency_ms: u64,
    last_paint: Instant,
    fps_smooth: f32,
    frames: u64,
    started: Instant,
    lang: UiLang,
    /// path → loaded GPU texture for image nodes (in-viewport paint).
    image_textures: HashMap<String, TextureHandle>,
    /// path → video playback session (in-viewport, not external player).
    video_sessions: HashMap<String, VideoSession>,
}

impl LiveViewApp {
    fn new(api_base: String, ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel::<PollMsg>();
        let (tx_interact, rx_interact) = mpsc::channel::<Value>();
        let api_poll = api_base.clone();
        let api_hb = api_base.clone();
        let api_int = api_base.clone();

        thread::Builder::new()
            .name("live-view-net".into())
            .spawn(move || {
                let agent = ureq::AgentBuilder::new()
                    .timeout_connect(Duration::from_secs(2))
                    .timeout_read(Duration::from_secs(3))
                    .build();
                let mut last_hb = Instant::now() - Duration::from_secs(10);
                loop {
                    let t0 = Instant::now();
                    let url = format!(
                        "{}/api/v1/ax/live-view/active",
                        api_poll.trim_end_matches('/')
                    );
                    match agent.get(&url).call() {
                        Ok(resp) => match resp.into_json::<ActiveResponse>() {
                            Ok(body) => {
                                let latency_ms = t0.elapsed().as_millis() as u64;
                                if body.ok == Some(false) {
                                    let _ = tx.send(PollMsg::Error {
                                        msg: body.error.unwrap_or_else(|| "ok=false".into()),
                                        latency_ms,
                                    });
                                } else if let Some(graph) = body.graph {
                                    let _ = tx.send(PollMsg::Snapshot {
                                        scene_id: body.scene_id.unwrap_or_default(),
                                        rev: body.rev.unwrap_or(graph.rev),
                                        updated_at: body.updated_at.unwrap_or(0),
                                        graph,
                                        latency_ms,
                                    });
                                } else {
                                    let _ = tx.send(PollMsg::Error {
                                        msg: "missing graph".into(),
                                        latency_ms,
                                    });
                                }
                            }
                            Err(e) => {
                                let _ = tx.send(PollMsg::Error {
                                    msg: format!("json: {e}"),
                                    latency_ms: t0.elapsed().as_millis() as u64,
                                });
                            }
                        },
                        Err(e) => {
                            let _ = tx.send(PollMsg::Error {
                                msg: format!("GET: {e}"),
                                latency_ms: t0.elapsed().as_millis() as u64,
                            });
                        }
                    }

                    if last_hb.elapsed() >= Duration::from_millis(HEARTBEAT_MS) {
                        let hb = format!(
                            "{}/api/v1/ax/live-view/heartbeat",
                            api_hb.trim_end_matches('/')
                        );
                        let _ = agent.post(&hb).call();
                        last_hb = Instant::now();
                    }

                    while let Ok(payload) = rx_interact.try_recv() {
                        let int_url = format!(
                            "{}/api/v1/ax/live-view/interaction",
                            api_int.trim_end_matches('/')
                        );
                        let _ = agent.post(&int_url).send_json(payload);
                    }

                    ctx.request_repaint();
                    thread::sleep(Duration::from_millis(POLL_MS));
                }
            })
            .expect("spawn live-view-net");

        Self {
            api_base,
            rx,
            tx_interact,
            scene_id: String::new(),
            rev: 0,
            updated_at: 0,
            graph: SceneGraph::default(),
            connected: false,
            last_error: None,
            selected_row: None,
            latency_ms: 0,
            image_textures: HashMap::new(),
            video_sessions: HashMap::new(),
            lang: ui_lang_from_env(),
            last_paint: Instant::now(),
            fps_smooth: 0.0,
            frames: 0,
            started: Instant::now(),
        }
    }

    fn drain(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                PollMsg::Snapshot {
                    scene_id,
                    rev,
                    updated_at,
                    graph,
                    latency_ms,
                } => {
                    self.scene_id = scene_id;
                    self.rev = rev;
                    self.updated_at = updated_at;
                    self.graph = graph;
                    self.connected = true;
                    self.last_error = None;
                    self.latency_ms = latency_ms;
                }
                PollMsg::Error { msg, latency_ms } => {
                    self.connected = false;
                    self.last_error = Some(msg);
                    self.latency_ms = latency_ms;
                }
            }
        }
    }

    fn post_interaction(&self, kind: &str, target: &str, extra: Value) {
        let body = build_interaction_body(
            kind,
            target,
            &self.scene_id,
            self.rev,
            extra,
        );
        let _ = self.tx_interact.send(body);
    }
}

/// Pure: build POST /live-view/interaction JSON (shipped viewport → API path).
fn build_interaction_body(
    kind: &str,
    target: &str,
    scene_id: &str,
    rev: u64,
    extra: Value,
) -> Value {
    let mut body = serde_json::json!({
        "kind": kind,
        "target": target,
        "scene_id": scene_id,
        "rev": rev,
        "actor": "human:viewport",
        "engine": ENGINE_ID,
    });
    if let Some(obj) = body.as_object_mut() {
        if let Some(map) = extra.as_object() {
            for (k, v) in map {
                obj.insert(k.clone(), v.clone());
            }
        }
    }
    body
}

/// Pure: classify viewport pick id into interaction kind.
fn classify_pick_kind(rid: &str) -> &str {
    if rid == "ask_yes" || rid == "ask_no" {
        rid
    } else {
        "select_row"
    }
}

/// Resolve ffmpeg/ffprobe binaries (desktop launch often has empty PATH extras).
fn find_media_tool(name: &str) -> String {
    let candidates = [
        format!("/opt/agentx/runtime/ffmpeg/bin/{name}"),
        format!("/usr/local/bin/{name}"),
        format!("/usr/bin/{name}"),
        name.to_string(),
    ];
    for c in &candidates {
        if c.contains('/') {
            if Path::new(c).is_file() {
                return c.clone();
            }
        } else if which_in_path(c) {
            return c.clone();
        }
    }
    name.to_string()
}

fn which_in_path(name: &str) -> bool {
    let Ok(path) = std::env::var("PATH") else {
        return false;
    };
    path.split(':').any(|dir| Path::new(dir).join(name).is_file())
}

/// Probe media duration with ffprobe (shipped video path). Returns seconds.
fn probe_video_duration(path: &str) -> Result<f64, String> {
    if !Path::new(path).is_file() {
        return Err(format!("not a file: {path}"));
    }
    let bin = find_media_tool("ffprobe");
    let out = std::process::Command::new(&bin)
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
            path,
        ])
        .output()
        .map_err(|e| format!("ffprobe spawn ({bin}): {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ffprobe failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    s.parse::<f64>()
        .map_err(|e| format!("ffprobe duration parse '{s}': {e}"))
}

/// Extract one video frame at `position_secs` into `out_png` via ffmpeg (in-viewport decode).
fn extract_video_frame(path: &str, position_secs: f64, out_png: &Path) -> Result<(), String> {
    if !Path::new(path).is_file() {
        return Err(format!("not a file: {path}"));
    }
    if let Some(parent) = out_png.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let ss = format!("{position_secs:.3}");
    let bin = find_media_tool("ffmpeg");
    let out = std::process::Command::new(&bin)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-ss",
            &ss,
            "-i",
            path,
            "-frames:v",
            "1",
            "-vf",
            "scale=640:-1",
            "-y",
            out_png.to_str().unwrap_or("/tmp/lv-frame.png"),
        ])
        .output()
        .map_err(|e| format!("ffmpeg spawn ({bin}): {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ffmpeg frame: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    if !out_png.is_file() {
        return Err("ffmpeg produced no frame file".into());
    }
    Ok(())
}

fn video_frame_cache_dir() -> std::path::PathBuf {
    std::env::temp_dir().join("agentos-live-view-frames")
}

fn video_frame_png_path(path: &str, position_secs: f64) -> std::path::PathBuf {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    path.hash(&mut h);
    // quantize to 200ms buckets for cache reuse
    let bucket = (position_secs * 5.0).floor() as i64;
    bucket.hash(&mut h);
    video_frame_cache_dir().join(format!("{:x}.png", h.finish()))
}

fn install_cjk_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for candidate in [
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/System/Library/Fonts/PingFang.ttc",
    ] {
        if let Ok(data) = std::fs::read(candidate) {
            fonts
                .font_data
                .insert("cjk".to_owned(), FontData::from_owned(data));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "cjk".to_owned());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push("cjk".to_owned());
            break;
        }
    }
    ctx.set_fonts(fonts);
}

fn apply_theme(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = PANEL2;
    v.faint_bg_color = PANEL2;
    v.override_text_color = Some(TEXT);
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.inactive.bg_fill = PANEL2;
    v.widgets.hovered.bg_fill = HOVER;
    v.widgets.active.bg_fill = HOVER;
    v.selection.bg_fill = sel_color();
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    v.widgets.noninteractive.fg_stroke.color = TEXT;
    v.widgets.inactive.fg_stroke.color = TEXT;
    v.widgets.hovered.fg_stroke.color = ACCENT;
    v.widgets.active.fg_stroke.color = ACCENT;
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.button_padding = Vec2::new(10.0, 5.0);
    });
}

/// Strip simple `**bold**` / `*italic*` / `` `code` `` for readable chrome (not full markdown).
fn strip_md_inline(s: &str) -> String {
    let mut out = s.to_string();
    while let Some(a) = out.find("**") {
        if let Some(b) = out[a + 2..].find("**") {
            let end = a + 2 + b;
            out.replace_range(end..end + 2, "");
            out.replace_range(a..a + 2, "");
        } else {
            break;
        }
    }
    // single-asterisk italic: *word* (avoid list markers handled separately)
    let mut chars: Vec<char> = out.chars().collect();
    let mut i = 0;
    while i + 2 < chars.len() {
        if chars[i] == '*' && chars[i + 1] != ' ' && chars[i + 1] != '*' {
            if let Some(j) = (i + 2..chars.len()).find(|&k| chars[k] == '*' && chars[k - 1] != ' ')
            {
                chars.remove(j);
                chars.remove(i);
                continue;
            }
        }
        i += 1;
    }
    out = chars.into_iter().collect();
    out = out.replace('`', "");
    out
}

fn render_markdown(ui: &mut egui::Ui, content: &str) {
    let lines: Vec<&str> = content.lines().collect();
    let mut i = 0;
    let mut in_fence = false;
    let mut fence_buf: Vec<String> = Vec::new();
    while i < lines.len() {
        let t = lines[i].trim_end();
        // fenced code ```
        if t.starts_with("```") {
            if in_fence {
                Frame::none()
                    .fill(PANEL2)
                    .inner_margin(Margin::same(8.0))
                    .show(ui, |ui| {
                        for fl in &fence_buf {
                            ui.label(
                                RichText::new(fl.as_str())
                                    .monospace()
                                    .size(12.0)
                                    .color(MUTED),
                            );
                        }
                    });
                fence_buf.clear();
                in_fence = false;
            } else {
                in_fence = true;
            }
            i += 1;
            continue;
        }
        if in_fence {
            fence_buf.push(t.to_string());
            i += 1;
            continue;
        }
        // GFM table block: header | --- | rows
        if t.contains('|') && i + 1 < lines.len() && lines[i + 1].contains("---") {
            let mut table_lines = vec![t.to_string()];
            i += 1; // skip separator
            i += 1;
            while i < lines.len() && lines[i].contains('|') && !lines[i].trim().is_empty() {
                table_lines.push(lines[i].trim_end().to_string());
                i += 1;
            }
            let parse_row = |row: &str| -> Vec<String> {
                row.split('|')
                    .map(|c| strip_md_inline(c.trim()))
                    .filter(|c| !c.is_empty() || true)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .filter(|c| !c.is_empty())
                    .collect()
            };
            let header = parse_row(&table_lines[0]);
            let body: Vec<Vec<String>> = table_lines[1..].iter().map(|r| parse_row(r)).collect();
            let n = header.len().max(1);
            Frame::none()
                .fill(PANEL2)
                .stroke(Stroke::new(1.0_f32, LINE))
                .inner_margin(Margin::same(6.0))
                .show(ui, |ui| {
                    egui::Grid::new(format!("md_table_{i}"))
                        .num_columns(n)
                        .striped(true)
                        .show(ui, |ui| {
                            for h in &header {
                                ui.label(RichText::new(h).strong().color(ACCENT).size(12.0));
                            }
                            ui.end_row();
                            for row in &body {
                                for c in 0..n {
                                    let cell = row.get(c).map(|s| s.as_str()).unwrap_or("");
                                    ui.label(RichText::new(cell).color(TEXT).size(12.0));
                                }
                                ui.end_row();
                            }
                        });
                });
            continue;
        }
        if let Some(rest) = t.strip_prefix("### ") {
            ui.add_space(4.0);
            ui.label(
                RichText::new(strip_md_inline(rest))
                    .size(15.0)
                    .strong()
                    .color(TEXT),
            );
        } else if let Some(rest) = t.strip_prefix("## ") {
            ui.add_space(6.0);
            ui.label(
                RichText::new(strip_md_inline(rest))
                    .size(17.0)
                    .strong()
                    .color(ACCENT),
            );
        } else if let Some(rest) = t.strip_prefix("# ") {
            ui.add_space(8.0);
            ui.label(
                RichText::new(strip_md_inline(rest))
                    .size(20.0)
                    .strong()
                    .color(ACCENT),
            );
        } else if let Some(rest) = t.strip_prefix("> ") {
            ui.horizontal(|ui| {
                ui.colored_label(ACCENT, "│");
                ui.label(RichText::new(strip_md_inline(rest)).color(MUTED));
            });
        } else if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            ui.horizontal(|ui| {
                ui.colored_label(ACCENT, "•");
                ui.label(RichText::new(strip_md_inline(rest)).color(TEXT));
            });
        } else if t.is_empty() {
            ui.add_space(4.0);
        } else {
            ui.label(RichText::new(strip_md_inline(t)).color(TEXT));
        }
        i += 1;
    }
    if in_fence && !fence_buf.is_empty() {
        for fl in &fence_buf {
            ui.label(RichText::new(fl.as_str()).monospace().size(12.0).color(MUTED));
        }
    }
}

fn render_table(
    ui: &mut egui::Ui,
    node: &Node,
    selected: &Option<String>,
    on_select: &mut dyn FnMut(String, usize, Vec<String>),
) {
    let props = node.props.as_ref();
    let columns: Vec<String> = props
        .and_then(|p| p.get("columns"))
        .and_then(|c| c.as_array())
        .map(|a| {
            a.iter()
                .map(|v| v.as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default();
    let rows: Vec<Vec<String>> = props
        .and_then(|p| p.get("rows"))
        .and_then(|r| r.as_array())
        .map(|a| {
            a.iter()
                .map(|row| {
                    row.as_array()
                        .map(|cells| {
                            cells
                                .iter()
                                .map(|c| {
                                    c.as_str()
                                        .map(|s| s.to_string())
                                        .unwrap_or_else(|| c.to_string())
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default();
    let row_ids: Vec<String> = props
        .and_then(|p| p.get("row_ids"))
        .and_then(|r| r.as_array())
        .map(|a| {
            a.iter()
                .map(|v| v.as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_else(|| {
            rows.iter()
                .enumerate()
                .map(|(i, r)| r.first().cloned().unwrap_or_else(|| format!("row_{i}")))
                .collect()
        });

    if columns.is_empty() {
        ui.colored_label(MUTED, "(empty table node)");
        return;
    }

    let n_cols = columns.len() + 1; // # + data
    // Cap height so sibling nodes (progress/diff/ask/video) stay visible below the table.
    // Unbounded ScrollArea.auto_shrink([false,false]) previously ate the whole CentralPanel.
    let row_h = 28.0_f32;
    let header_h = 32.0_f32;
    let max_table_h = (header_h + row_h * (rows.len() as f32 + 0.5) + 16.0)
        .clamp(80.0, 280.0)
        .min(ui.available_height() * 0.45);
    Frame::none()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, LINE))
        .rounding(Rounding::same(4.0))
        .inner_margin(Margin::same(0.0))
        .show(ui, |ui| {
            egui::ScrollArea::both()
                .max_height(max_table_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Grid::new(format!("native_table_{}", node.id))
                        .num_columns(n_cols)
                        .striped(false)
                        .min_col_width(72.0)
                        .spacing([1.0, 1.0])
                        .show(ui, |ui| {
                            // header
                            ui.allocate_ui(Vec2::new(36.0, 30.0), |ui| {
                                ui.centered_and_justified(|ui| {
                                    ui.label(RichText::new("#").strong().color(MUTED).size(12.0));
                                });
                            });
                            for col in &columns {
                                Frame::none()
                                    .fill(PANEL2)
                                    .inner_margin(Margin::symmetric(10.0, 7.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(col)
                                                .strong()
                                                .color(ACCENT)
                                                .size(12.5),
                                        );
                                    });
                            }
                            ui.end_row();

                            for (i, row) in rows.iter().enumerate() {
                                let rid = row_ids
                                    .get(i)
                                    .cloned()
                                    .unwrap_or_else(|| format!("row_{i}"));
                                let is_sel = selected.as_ref() == Some(&rid);
                                let row_bg = if is_sel { sel_color() } else { Color32::TRANSPARENT };

                                // row number cell (clickable)
                                let num_resp = ui.allocate_response(
                                    Vec2::new(36.0, 28.0),
                                    Sense::click(),
                                );
                                if num_resp.hovered() || is_sel {
                                    ui.painter().rect_filled(num_resp.rect, 0.0, if is_sel { sel_color() } else { HOVER });
                                }
                                ui.painter().text(
                                    num_resp.rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    format!("{}", i + 1),
                                    egui::FontId::proportional(12.0),
                                    MUTED,
                                );
                                if num_resp.clicked() {
                                    on_select(rid.clone(), i, row.clone());
                                }

                                for ci in 0..columns.len() {
                                    let text = row.get(ci).map(|s| s.as_str()).unwrap_or("");
                                    let (rect, resp) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width().max(90.0), 28.0),
                                        Sense::click(),
                                    );
                                    let fill = if is_sel {
                                        row_bg
                                    } else if resp.hovered() {
                                        HOVER
                                    } else {
                                        Color32::TRANSPARENT
                                    };
                                    if fill != Color32::TRANSPARENT {
                                        ui.painter().rect_filled(rect, 0.0, fill);
                                    }
                                    ui.painter().text(
                                        rect.left_center() + Vec2::new(10.0, 0.0),
                                        egui::Align2::LEFT_CENTER,
                                        text,
                                        egui::FontId::proportional(13.0),
                                        TEXT,
                                    );
                                    if resp.clicked() {
                                        on_select(rid.clone(), i, row.clone());
                                    }
                                }
                                ui.end_row();
                            }
                        });
                });
        });
}

fn render_node(
    ui: &mut egui::Ui,
    node: &Node,
    selected: &Option<String>,
    textures: &mut HashMap<String, TextureHandle>,
    video_sessions: &mut HashMap<String, VideoSession>,
    lang: UiLang,
    on_select: &mut dyn FnMut(String, usize, Vec<String>),
) {
    match node.node_type.as_str() {
        "region" => {
            for child in &node.children {
                render_node(ui, child, selected, textures, video_sessions, lang, on_select);
                ui.add_space(8.0);
            }
        }
        "table" => render_table(ui, node, selected, on_select),
        "markdown" => {
            let content = node
                .props
                .as_ref()
                .and_then(|p| p.get("content"))
                .and_then(|c| c.as_str())
                .unwrap_or("");
            Frame::none()
                .fill(PANEL)
                .stroke(Stroke::new(1.0_f32, LINE))
                .rounding(Rounding::same(4.0))
                .inner_margin(Margin::same(14.0))
                .show(ui, |ui| render_markdown(ui, content));
        }
        "text" => {
            let content = node
                .props
                .as_ref()
                .and_then(|p| p.get("content"))
                .and_then(|c| c.as_str())
                .unwrap_or("");
            ui.label(RichText::new(content).color(TEXT));
        }
        "document" => render_document(ui, node),
        "image" => render_image(ui, node, textures),
        "video" => render_video(ui, node, video_sessions, textures, lang),
        "progress" => render_progress(ui, node),
        "diff" => render_diff(ui, node),
        "ask_bar" => render_ask_bar(ui, node, on_select),
        "empty" => {
            let content = node
                .props
                .as_ref()
                .and_then(|p| p.get("content"))
                .and_then(|c| c.as_str())
                .unwrap_or("Waiting for agent scene graph");
            ui.vertical_centered(|ui| {
                ui.add_space(80.0);
                ui.label(RichText::new(content).color(MUTED).size(14.0));
                ui.label(
                    RichText::new(tr(
                        lang,
                        "原生视口 · Agent 经 view.* 驱动内容",
                        "Native viewport · agent drives content via view.*",
                    ))
                    .color(MUTED)
                    .size(12.0),
                );
            });
        }
        other => {
            // Unknown type: degrade, never panic
            ui.colored_label(
                MUTED,
                format!("unrecognized node type: {other} (id={}) — degraded", node.id),
            );
            if let Some(p) = &node.props {
                ui.label(RichText::new(p.to_string()).small().color(MUTED));
            }
        }
    }
}

fn prop_s<'a>(node: &'a Node, key: &str) -> Option<&'a str> {
    node.props
        .as_ref()
        .and_then(|p| p.get(key))
        .and_then(|c| c.as_str())
}

/// Pure: resolve document title + body from node props (content or path).
fn document_resolved(node: &Node) -> (String, String) {
    let title = prop_s(node, "title").unwrap_or("Document").to_string();
    let mut body = prop_s(node, "content").unwrap_or("").to_string();
    if body.is_empty() {
        if let Some(path) = prop_s(node, "path") {
            body = std::fs::read_to_string(path).unwrap_or_else(|e| {
                format!("(document path unreadable: {path}: {e})")
            });
        }
    }
    (title, body)
}

/// Pure: decode PNG/JPEG from filesystem into RGBA ColorImage (shipped image path).
fn decode_image_file(path: &str) -> Result<ColorImage, String> {
    let p = Path::new(path);
    if !p.is_file() {
        return Err(format!("not a file: {path}"));
    }
    let img = image::open(p).map_err(|e| format!("decode failed: {e}"))?;
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    if size[0] == 0 || size[1] == 0 {
        return Err("empty image dimensions".into());
    }
    Ok(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

/// Pure: progress 0..=100 from node props.
fn progress_value(node: &Node) -> f32 {
    node.props
        .as_ref()
        .and_then(|p| p.get("value"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
        .clamp(0.0, 100.0) as f32
}

/// Pure: video path + whether file exists (in-viewport surface readiness).
fn video_path_state(node: &Node) -> (String, bool) {
    let path = prop_s(node, "path")
        .or_else(|| prop_s(node, "uri"))
        .unwrap_or("")
        .to_string();
    let exists = !path.is_empty() && Path::new(&path).is_file();
    (path, exists)
}

fn render_document(ui: &mut egui::Ui, node: &Node) {
    let (title, body) = document_resolved(node);
    Frame::none()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, LINE))
        .rounding(Rounding::same(4.0))
        .inner_margin(Margin::same(12.0))
        .show(ui, |ui| {
            ui.label(RichText::new(title).strong().color(ACCENT).size(15.0));
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .show(ui, |ui| {
                    // Agent often puts markdown in document.content — render it, not raw **stars**.
                    if body.contains('#') || body.contains("**") || body.contains("\n- ") {
                        render_markdown(ui, &body);
                    } else {
                        ui.label(RichText::new(body).color(TEXT).size(13.0));
                    }
                });
        });
}

fn render_image(
    ui: &mut egui::Ui,
    node: &Node,
    textures: &mut HashMap<String, TextureHandle>,
) {
    let path = prop_s(node, "path")
        .or_else(|| prop_s(node, "uri"))
        .unwrap_or("");
    let alt = prop_s(node, "alt").unwrap_or("image");
    Frame::none()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, LINE))
        .inner_margin(Margin::same(10.0))
        .show(ui, |ui| {
            ui.label(RichText::new(format!("🖼 {alt}")).color(TEXT));
            if path.is_empty() {
                ui.colored_label(MUTED, "(no path)");
                return;
            }
            if !Path::new(path).is_file() {
                ui.colored_label(
                    MUTED,
                    format!("image path missing or unreadable: {path} (placeholder)"),
                );
                return;
            }
            // Decode + upload texture once per path; paint bitmap in-viewport.
            if !textures.contains_key(path) {
                match decode_image_file(path) {
                    Ok(color) => {
                        let handle = ui.ctx().load_texture(
                            format!("lv_img_{}", path),
                            color,
                            TextureOptions::LINEAR,
                        );
                        textures.insert(path.to_string(), handle);
                    }
                    Err(e) => {
                        ui.colored_label(ERR, format!("image decode failed: {e}"));
                        return;
                    }
                }
            }
            if let Some(tex) = textures.get(path) {
                let max_w = ui.available_width().min(480.0);
                let size = tex.size_vec2();
                let scale = (max_w / size.x).min(1.0).min(320.0 / size.y.max(1.0));
                let show = size * scale;
                ui.image((tex.id(), show));
                ui.label(
                    RichText::new(format!("{}×{} · painted", size.x as u32, size.y as u32))
                        .small()
                        .color(MUTED),
                );
            }
        });
}

fn render_video(
    ui: &mut egui::Ui,
    node: &Node,
    sessions: &mut HashMap<String, VideoSession>,
    textures: &mut HashMap<String, TextureHandle>,
    lang: UiLang,
) {
    let label = prop_s(node, "label").unwrap_or("video");
    let (path, exists) = video_path_state(node);
    Frame::none()
        .fill(PANEL2)
        .stroke(Stroke::new(1.0_f32, ACCENT))
        .inner_margin(Margin::same(12.0))
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!("▶ {label}"))
                    .strong()
                    .color(TEXT),
            );
            if path.is_empty() {
                ui.colored_label(
                    MUTED,
                    tr(
                        lang,
                        "video 节点无 path（视口内占位，非外部播放器）",
                        "video node: no path (in-viewport placeholder, not external player)",
                    ),
                );
                return;
            }
            ui.label(RichText::new(format!("path: {path}")).small().color(MUTED));
            if !exists {
                ui.colored_label(
                    MUTED,
                    tr(
                        lang,
                        "文件不存在 — 视口内失败占位（禁止 xdg-open）",
                        "file missing — in-viewport failure placeholder (not xdg-open)",
                    ),
                );
                return;
            }

            // Ensure session + duration
            if !sessions.contains_key(&path) {
                let dur = probe_video_duration(&path).unwrap_or(0.0);
                sessions.insert(path.clone(), VideoSession::new(dur));
            }
            let sess = sessions.get_mut(&path).expect("session just inserted");
            let pos = sess.tick();
            let dur = sess.duration_secs.max(0.001);

            // Extract frame when missing or position moved / just started play
            let need_frame = sess.frame_cache_key.is_empty()
                || (pos - sess.frame_at_secs).abs() >= 0.2
                || sess.last_frame_extract.elapsed() >= Duration::from_millis(250);
            if need_frame {
                let out = video_frame_png_path(&path, pos);
                match extract_video_frame(&path, pos, &out) {
                    Ok(()) => {
                        let key = out.to_string_lossy().to_string();
                        // drop old texture entry for this path prefix
                        if let Ok(color) = decode_image_file(&key) {
                            let handle = ui.ctx().load_texture(
                                format!("lv_vid_{}_{}", path, (pos * 10.0) as i64),
                                color,
                                TextureOptions::LINEAR,
                            );
                            textures.insert(key.clone(), handle);
                            sess.frame_cache_key = key;
                            sess.frame_at_secs = pos;
                            sess.last_frame_extract = Instant::now();
                        }
                    }
                    Err(e) => {
                        ui.colored_label(
                            ERR,
                            format!(
                                "{}: {e}",
                                tr(lang, "帧解码失败", "frame decode failed")
                            ),
                        );
                    }
                }
            }

            if !sess.frame_cache_key.is_empty() {
                if let Some(tex) = textures.get(&sess.frame_cache_key) {
                    // Cap so sibling progress/ask below still paint (same class of bug as table).
                    let max_w = ui.available_width().min(560.0);
                    let max_h = 220.0_f32;
                    let size = tex.size_vec2();
                    let scale = (max_w / size.x.max(1.0))
                        .min(max_h / size.y.max(1.0))
                        .min(1.0);
                    ui.image((tex.id(), size * scale));
                }
            }

            let mut playing = sess.playing;
            ui.horizontal(|ui| {
                let play_l = tr(lang, "播放", "Play");
                let pause_l = tr(lang, "暂停", "Pause");
                if ui
                    .button(RichText::new(if playing {
                        pause_l
                    } else {
                        play_l
                    }))
                    .clicked()
                {
                    playing = !playing;
                }
                ui.label(
                    RichText::new(format!("{pos:.1}s / {dur:.1}s"))
                        .monospace()
                        .size(12.0)
                        .color(MUTED),
                );
            });
            sess.playing = playing;
            let mut slider = pos as f32;
            let max = dur as f32;
            if ui
                .add(egui::Slider::new(&mut slider, 0.0..=max).show_value(false))
                .changed()
            {
                sess.position_secs = slider as f64;
                sess.frame_at_secs = -1.0; // force re-extract
            }
            ui.label(
                RichText::new(tr(
                    lang,
                    "视口内 ffmpeg 帧解码 · 非外部播放器",
                    "in-viewport ffmpeg frame decode · not external player",
                ))
                .small()
                .color(ACCENT),
            );
        });
}

fn render_progress(ui: &mut egui::Ui, node: &Node) {
    let value = progress_value(node);
    let label = prop_s(node, "label").unwrap_or("progress");
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(TEXT));
        ui.add(egui::ProgressBar::new(value / 100.0).text(format!("{value:.0}%")));
    });
}

/// Pure: line-oriented diff pairs for dual-pane render (left/right or unified lines).
fn diff_line_pairs(left: &str, right: &str) -> Vec<(String, String, &'static str)> {
    let l: Vec<&str> = left.lines().collect();
    let r: Vec<&str> = right.lines().collect();
    let n = l.len().max(r.len());
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let a = l.get(i).copied().unwrap_or("");
        let b = r.get(i).copied().unwrap_or("");
        let tag = if a == b {
            "same"
        } else if a.is_empty() {
            "add"
        } else if b.is_empty() {
            "del"
        } else {
            "chg"
        };
        out.push((a.to_string(), b.to_string(), tag));
    }
    out
}

fn render_diff(ui: &mut egui::Ui, node: &Node) {
    let left = prop_s(node, "left")
        .or_else(|| prop_s(node, "before"))
        .unwrap_or("");
    let right = prop_s(node, "right")
        .or_else(|| prop_s(node, "after"))
        .unwrap_or("");
    let title = prop_s(node, "title").unwrap_or("diff");
    Frame::none()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, LINE))
        .inner_margin(Margin::same(10.0))
        .show(ui, |ui| {
            ui.label(RichText::new(title).strong().color(ACCENT));
            ui.add_space(4.0);
            let pairs = diff_line_pairs(left, right);
            egui::ScrollArea::vertical()
                .max_height(240.0)
                .show(ui, |ui| {
                    egui::Grid::new(format!("diff_{}", node.id))
                        .num_columns(3)
                        .striped(true)
                        .min_col_width(40.0)
                        .show(ui, |ui| {
                            ui.label(RichText::new("#").small().color(MUTED));
                            ui.label(RichText::new("before").small().color(MUTED));
                            ui.label(RichText::new("after").small().color(MUTED));
                            ui.end_row();
                            for (i, (a, b, tag)) in pairs.iter().enumerate() {
                                let (ca, cb) = match *tag {
                                    "same" => (MUTED, MUTED),
                                    "add" => (MUTED, ACCENT),
                                    "del" => (ERR, MUTED),
                                    _ => (TEXT, ACCENT),
                                };
                                ui.label(RichText::new(format!("{}", i + 1)).small().color(MUTED));
                                ui.label(RichText::new(a).color(ca).monospace().size(12.0));
                                ui.label(RichText::new(b).color(cb).monospace().size(12.0));
                                ui.end_row();
                            }
                        });
                });
        });
}

fn render_ask_bar(
    ui: &mut egui::Ui,
    node: &Node,
    on_select: &mut dyn FnMut(String, usize, Vec<String>),
) {
    let prompt = prop_s(node, "prompt")
        .or_else(|| prop_s(node, "content"))
        .unwrap_or("Confirm?");
    let yes = prop_s(node, "confirm_label").unwrap_or("Confirm");
    let no = prop_s(node, "cancel_label").unwrap_or("Cancel");
    Frame::none()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, ACCENT))
        .inner_margin(Margin::same(12.0))
        .show(ui, |ui| {
            ui.label(RichText::new(prompt).strong().color(TEXT));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new(yes).strong().color(ACCENT)).clicked() {
                    on_select(
                        "ask_yes".into(),
                        0,
                        vec!["ask_yes".into(), node.id.clone()],
                    );
                }
                if ui.button(RichText::new(no)).clicked() {
                    on_select(
                        "ask_no".into(),
                        1,
                        vec!["ask_no".into(), node.id.clone()],
                    );
                }
            });
        });
}

impl eframe::App for LiveViewApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain();
        self.frames = self.frames.wrapping_add(1);
        let dt = self.last_paint.elapsed().as_secs_f32().max(1e-4);
        self.last_paint = Instant::now();
        let inst_fps = 1.0 / dt;
        self.fps_smooth = if self.fps_smooth <= 0.0 {
            inst_fps
        } else {
            self.fps_smooth * 0.9 + inst_fps * 0.1
        };

        // ── Menu bar (native app chrome) ──
        egui::TopBottomPanel::top("menubar")
            .exact_height(28.0)
            .frame(Frame::none().fill(PANEL2).stroke(Stroke::new(1.0_f32, LINE)))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(8.0);
                    ui.menu_button(
                        RichText::new(tr(self.lang, "实时视口", "Live View"))
                            .strong()
                            .color(TEXT),
                        |ui| {
                            ui.label(RichText::new(ENGINE_ID).small().color(MUTED));
                            ui.separator();
                            if ui
                                .button(tr(self.lang, "立即刷新场景", "Reload scene now"))
                                .clicked()
                            {
                                ctx.request_repaint();
                                ui.close_menu();
                            }
                            if ui.button(tr(self.lang, "退出", "Quit")).clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        },
                    );
                    ui.label(RichText::new("·").color(MUTED));
                    ui.label(
                        RichText::new(tr(self.lang, "主视口", "Viewport"))
                            .color(MUTED)
                            .size(12.0),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        let led = if self.connected { ACCENT } else { ERR };
                        ui.colored_label(
                            led,
                            if self.connected {
                                tr(self.lang, "● 在线", "● LIVE")
                            } else {
                                tr(self.lang, "● 离线", "● OFF")
                            },
                        );
                    });
                });
            });

        // ── Toolbar ──
        egui::TopBottomPanel::top("toolbar")
            .exact_height(40.0)
            .frame(Frame::none().fill(PANEL).inner_margin(Margin::symmetric(10.0, 6.0)))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new(if self.graph.title.is_empty() {
                            "—"
                        } else {
                            &self.graph.title
                        })
                        .strong()
                        .size(15.0)
                        .color(TEXT),
                    );
                    ui.add_space(12.0);
                    if let Some(tid) = &self.graph.task_id {
                        ui.label(RichText::new(format!("task {tid}")).size(12.0).color(MUTED));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .button(RichText::new(tr(self.lang, "清除选中", "Clear selection")).size(12.0))
                            .clicked()
                        {
                            self.selected_row = None;
                        }
                        ui.label(
                            RichText::new(format!("scene {}  rev {}", self.scene_id, self.rev))
                                .monospace()
                                .size(11.0)
                                .color(MUTED),
                        );
                    });
                });
            });

        // ── Status bar ──
        egui::TopBottomPanel::bottom("status")
            .exact_height(26.0)
            .frame(Frame::none().fill(PANEL2).stroke(Stroke::new(1.0_f32, LINE)))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(ENGINE_ID)
                            .size(11.0)
                            .color(MUTED),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(format!(
                                "fps {:.0} · poll {}ms · uptime {}s · api {}",
                                self.fps_smooth,
                                self.latency_ms,
                                self.started.elapsed().as_secs(),
                                self.api_base
                            ))
                            .size(11.0)
                            .monospace()
                            .color(MUTED),
                        );
                    });
                });
            });

        // ── Main + side inspector ──
        egui::SidePanel::right("inspector")
            .default_width(220.0)
            .resizable(true)
            .frame(Frame::none().fill(PANEL).inner_margin(Margin::same(12.0)))
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(tr(self.lang, "检查器", "Inspector"))
                        .strong()
                        .color(ACCENT),
                );
                ui.add_space(6.0);
                ui.label(RichText::new(tr(self.lang, "引擎", "Engine")).small().color(MUTED));
                ui.label(RichText::new("native egui widgets").color(TEXT).size(12.0));
                ui.label(RichText::new("GPU: OpenGL (glow/mesa)").color(TEXT).size(12.0));
                ui.label(RichText::new("HTML/WebView: none").color(TEXT).size(12.0));
                ui.separator();
                ui.label(RichText::new(tr(self.lang, "场景", "Scene")).small().color(MUTED));
                ui.monospace(format!("id: {}", self.scene_id));
                ui.monospace(format!("rev: {}", self.rev));
                ui.monospace(format!("schema: {}", self.graph.schema));
                ui.monospace(format!("updated_at: {}", self.updated_at));
                if let Some(p) = self.graph.root.children.first() {
                    ui.monospace(format!("primary: {}", p.node_type));
                }
                ui.separator();
                ui.label(
                    RichText::new(tr(self.lang, "选中", "Selection"))
                        .small()
                        .color(MUTED),
                );
                ui.label(
                    RichText::new(
                        self.selected_row
                            .as_deref()
                            .unwrap_or("(none)"),
                    )
                    .color(TEXT),
                );
                if let Some(err) = &self.last_error {
                    ui.separator();
                    ui.colored_label(ERR, format!("error: {err}"));
                }
            });

        egui::CentralPanel::default()
            .frame(Frame::none().fill(BG).inner_margin(Margin::same(14.0)))
            .show(ctx, |ui| {
                let mut pick: Option<(String, usize, Vec<String>)> = None;
                {
                    let mut on_select = |rid: String, idx: usize, cells: Vec<String>| {
                        pick = Some((rid, idx, cells));
                    };
                    if self.graph.root.id.is_empty() && self.graph.root.children.is_empty() {
                        ui.vertical_centered(|ui| {
                            ui.add_space(100.0);
                            ui.label(
                                RichText::new(tr(
                                    self.lang,
                                    "无活动场景图",
                                    "No active scene graph",
                                ))
                                .size(16.0)
                                .color(MUTED),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "Polling {}/api/v1/ax/live-view/active",
                                    self.api_base
                                ))
                                .size(12.0)
                                .color(MUTED),
                            );
                        });
                    } else {
                        render_node(
                            ui,
                            &self.graph.root,
                            &self.selected_row,
                            &mut self.image_textures,
                            &mut self.video_sessions,
                            self.lang,
                            &mut on_select,
                        );
                    }
                }
                if let Some((rid, idx, cells)) = pick {
                    self.selected_row = Some(rid.clone());
                    let kind = classify_pick_kind(&rid);
                    self.post_interaction(
                        kind,
                        &rid,
                        serde_json::json!({ "row_index": idx, "cells": cells }),
                    );
                }
            });

        ctx.request_repaint_after(Duration::from_millis(16)); // ~60fps paint loop
    }
}

/// Pure path tests: synthetic Node fixtures exercise shipped resolve/decode helpers.
#[cfg(test)]
mod node_fixture_tests {
    use super::*;

    fn node(ty: &str, props: serde_json::Value) -> Node {
        Node {
            id: format!("n_{ty}"),
            node_type: ty.into(),
            slot: None,
            props: Some(props),
            children: vec![],
        }
    }

    #[test]
    fn document_resolved_from_content_and_path() {
        let n = node(
            "document",
            serde_json::json!({"title": "T1", "content": "hello body"}),
        );
        let (title, body) = document_resolved(&n);
        assert_eq!(title, "T1");
        assert_eq!(body, "hello body");

        let dir = std::env::temp_dir().join(format!("lv_doc_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("note.txt");
        std::fs::write(&p, "from file").unwrap();
        let n2 = node(
            "document",
            serde_json::json!({"title": "File", "path": p.to_string_lossy()}),
        );
        let (_, body2) = document_resolved(&n2);
        assert_eq!(body2, "from file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn decode_image_file_png_roundtrip() {
        // Encode a real 2×2 RGBA via image crate, then decode with shipped helper.
        let dir = std::env::temp_dir().join(format!("lv_img_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("px.png");
        {
            let mut img = image::RgbaImage::new(2, 2);
            for px in img.pixels_mut() {
                *px = image::Rgba([0x3d, 0xf5, 0x9a, 0xff]);
            }
            img.save(&p).expect("write png");
        }
        let ci = decode_image_file(p.to_str().unwrap()).expect("decode png");
        assert_eq!(ci.width(), 2);
        assert_eq!(ci.height(), 2);
        assert_eq!(ci.pixels.len(), 4);
        // Missing path fails (placeholder path, not external player)
        assert!(decode_image_file("/no/such/image.png").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn progress_and_video_and_ask_props_resolve() {
        let p = node("progress", serde_json::json!({"value": 66.0, "label": "job"}));
        assert!((progress_value(&p) - 66.0).abs() < 0.01);

        let v = node(
            "video",
            serde_json::json!({"path": "/no/such/video.mp4", "label": "clip"}),
        );
        let (path, exists) = video_path_state(&v);
        assert_eq!(path, "/no/such/video.mp4");
        assert!(!exists);

        let a = node(
            "ask_bar",
            serde_json::json!({"prompt": "OK?", "confirm_label": "Yes"}),
        );
        assert_eq!(prop_s(&a, "prompt"), Some("OK?"));
        assert_eq!(prop_s(&a, "confirm_label"), Some("Yes"));
    }

    #[test]
    fn interaction_body_and_pick_kind_shipped_path() {
        let body = build_interaction_body(
            "select_row",
            "r2",
            "scn_demo",
            3,
            serde_json::json!({"row_index": 1, "cells": ["r2", "Beta"]}),
        );
        assert_eq!(body["kind"], "select_row");
        assert_eq!(body["target"], "r2");
        assert_eq!(body["scene_id"], "scn_demo");
        assert_eq!(body["rev"], 3);
        assert_eq!(body["actor"], "human:viewport");
        assert_eq!(body["row_index"], 1);
        assert_eq!(classify_pick_kind("ask_yes"), "ask_yes");
        assert_eq!(classify_pick_kind("ask_no"), "ask_no");
        assert_eq!(classify_pick_kind("row_7"), "select_row");
    }

    #[test]
    fn ui_lang_from_locale_tags_zh_en() {
        assert_eq!(ui_lang_from_locale_tags(&["zh_CN.UTF-8"]), UiLang::Zh);
        assert_eq!(ui_lang_from_locale_tags(&["en_US.UTF-8"]), UiLang::En);
        assert_eq!(ui_lang_from_locale_tags(&["C"]), UiLang::En);
        assert_eq!(
            ui_lang_from_locale_tags(&["", "zh:en"]),
            UiLang::Zh
        );
        assert_eq!(tr(UiLang::En, "退出", "Quit"), "Quit");
        assert_eq!(tr(UiLang::Zh, "退出", "Quit"), "退出");
    }

    #[test]
    fn diff_line_pairs_marks_change_add_del() {
        let pairs = diff_line_pairs("a\nb\nc", "a\nB\nc\nd");
        assert_eq!(pairs.len(), 4);
        assert_eq!(pairs[0].2, "same");
        assert_eq!(pairs[1].2, "chg");
        assert_eq!(pairs[1].0, "b");
        assert_eq!(pairs[1].1, "B");
        assert_eq!(pairs[3].2, "add");
        assert_eq!(pairs[3].1, "d");
    }

    #[test]
    fn video_session_tick_advances_when_playing() {
        let mut s = VideoSession::new(2.0);
        s.playing = true;
        s.last_tick = Instant::now() - Duration::from_millis(200);
        let p = s.tick();
        assert!(p > 0.05, "position should advance, got {p}");
        assert!(p <= 2.0);
    }

    #[test]
    fn video_ffmpeg_frame_roundtrip_when_available() {
        // Real path: generate 1s clip with ffmpeg, probe duration, extract frame, decode PNG.
        let dir = std::env::temp_dir().join(format!("lv_vid_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mp4 = dir.join("clip.mp4");
        let gen = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=0x3DF59A:s=64x48:d=1",
                "-y",
                mp4.to_str().unwrap(),
            ])
            .output();
        match gen {
            Ok(o) if o.status.success() && mp4.is_file() => {
                let dur = probe_video_duration(mp4.to_str().unwrap()).expect("duration");
                assert!(dur > 0.5 && dur < 3.0, "duration={dur}");
                let frame = dir.join("f0.png");
                extract_video_frame(mp4.to_str().unwrap(), 0.1, &frame).expect("frame");
                let ci = decode_image_file(frame.to_str().unwrap()).expect("decode frame");
                assert!(ci.width() > 0 && ci.height() > 0);
                // Missing media fails honestly
                assert!(probe_video_duration("/no/such/clip.mp4").is_err());
            }
            _ => {
                // Environment without ffmpeg: still prove missing-file path fails (not silent pass theater).
                assert!(probe_video_duration("/no/such/clip.mp4").is_err());
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn structural_arms_still_present() {
        let src = include_str!("main.rs");
        for ty in [
            "\"document\"",
            "\"image\"",
            "\"video\"",
            "\"progress\"",
            "\"diff\"",
            "\"ask_bar\"",
        ] {
            assert!(src.contains(ty), "missing arm {ty}");
        }
        assert!(src.contains("decode_image_file"));
        assert!(src.contains("load_texture"));
        assert!(src.contains("extract_video_frame"));
        assert!(src.contains("build_interaction_body"));
        assert!(src.contains("diff_line_pairs"));
        assert!(!src.contains("Command::new(\"xdg-open\")"));
        // accesskit intentionally off (Cargo features) — no external player success path
        assert!(!src.contains("Command::new(\"ffplay\")"));
    }
}

fn main() -> eframe::Result<()> {
    // Single-instance: avoid stacking multiple Live View windows.
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::io::AsRawFd;
        let lock_path = std::env::temp_dir().join("agentos-live-view.single.lock");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&lock_path)
        {
            extern "C" {
                fn flock(fd: i32, operation: i32) -> i32;
            }
            const LOCK_EX: i32 = 2;
            const LOCK_NB: i32 = 4;
            let rc = unsafe { flock(f.as_raw_fd(), LOCK_EX | LOCK_NB) };
            if rc != 0 {
                eprintln!(
                    "agentos-live-view: already running ({})",
                    lock_path.display()
                );
                std::process::exit(0);
            }
            let _ = writeln!(f, "{}", std::process::id());
            // Hold lock for process lifetime.
            std::mem::forget(f);
        }
    }

    let api_base = default_api_base();
    let title = "AgentOS Live View";
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([900.0, 560.0])
            .with_title(title)
            .with_app_id("net.agentnet.LiveView"),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            install_cjk_fonts(&cc.egui_ctx);
            apply_theme(&cc.egui_ctx);
            Ok(Box::new(LiveViewApp::new(api_base, cc.egui_ctx.clone())))
        }),
    )
}
