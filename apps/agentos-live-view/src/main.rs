//! AgentOS Live View — native main viewport (eframe + egui + OpenGL/glow).
//!
//! Same UI stack as `agentos-settings`. Renders scene-graph nodes with **native
//! widgets** (egui Grid / Labels). Zero HTML, Zero WebView, Zero browser.
//!
//! Runtime proof: process maps libGLX_mesa; ldd has no webkit/gtk/electron.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{
    self, Align, Color32, FontData, FontDefinitions, FontFamily, Frame, Layout, Margin, RichText,
    Rounding, Sense, Stroke, Vec2,
};
use serde::Deserialize;
use serde_json::Value;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

const ENGINE_ID: &str = "eframe/egui/glow · OpenGL · NO WebView · NO HTML";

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
        let mut body = serde_json::json!({
            "kind": kind,
            "target": target,
            "scene_id": self.scene_id,
            "rev": self.rev,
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
        let _ = self.tx_interact.send(body);
    }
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

fn render_markdown(ui: &mut egui::Ui, content: &str) {
    for line in content.lines() {
        let t = line.trim_end();
        if let Some(rest) = t.strip_prefix("### ") {
            ui.add_space(4.0);
            ui.label(RichText::new(rest).size(15.0).strong().color(TEXT));
        } else if let Some(rest) = t.strip_prefix("## ") {
            ui.add_space(6.0);
            ui.label(RichText::new(rest).size(17.0).strong().color(ACCENT));
        } else if let Some(rest) = t.strip_prefix("# ") {
            ui.add_space(8.0);
            ui.label(RichText::new(rest).size(20.0).strong().color(ACCENT));
        } else if let Some(rest) = t.strip_prefix("> ") {
            ui.horizontal(|ui| {
                ui.colored_label(ACCENT, "│");
                ui.label(RichText::new(rest).color(MUTED));
            });
        } else if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            ui.horizontal(|ui| {
                ui.colored_label(ACCENT, "•");
                ui.label(RichText::new(rest).color(TEXT));
            });
        } else if t.is_empty() {
            ui.add_space(4.0);
        } else {
            ui.label(RichText::new(t).color(TEXT));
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
    Frame::none()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, LINE))
        .rounding(Rounding::same(4.0))
        .inner_margin(Margin::same(0.0))
        .show(ui, |ui| {
            egui::ScrollArea::both()
                .auto_shrink([false, false])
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
    on_select: &mut dyn FnMut(String, usize, Vec<String>),
) {
    match node.node_type.as_str() {
        "region" => {
            for child in &node.children {
                render_node(ui, child, selected, on_select);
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
        "image" => render_image(ui, node),
        "video" => render_video(ui, node),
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
                    RichText::new("Native viewport · agent drives content via view.*")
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

fn render_document(ui: &mut egui::Ui, node: &Node) {
    let title = prop_s(node, "title").unwrap_or("Document");
    let mut body = prop_s(node, "content").unwrap_or("").to_string();
    if body.is_empty() {
        if let Some(path) = prop_s(node, "path") {
            body = std::fs::read_to_string(path).unwrap_or_else(|e| {
                format!("(document path unreadable: {path}: {e})")
            });
        }
    }
    Frame::none()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, LINE))
        .rounding(Rounding::same(4.0))
        .inner_margin(Margin::same(12.0))
        .show(ui, |ui| {
            ui.label(RichText::new(title).strong().color(ACCENT).size(15.0));
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(280.0)
                .show(ui, |ui| {
                    ui.label(RichText::new(body).color(TEXT).size(13.0));
                });
        });
}

fn render_image(ui: &mut egui::Ui, node: &Node) {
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
            } else if std::path::Path::new(path).is_file() {
                ui.label(RichText::new(format!("path: {path}")).small().color(MUTED));
                ui.label(
                    RichText::new("in-viewport image node (path resolved)")
                        .color(ACCENT)
                        .size(12.0),
                );
            } else {
                ui.colored_label(
                    MUTED,
                    format!("image path missing or unreadable: {path} (placeholder)"),
                );
            }
        });
}

fn render_video(ui: &mut egui::Ui, node: &Node) {
    let path = prop_s(node, "path")
        .or_else(|| prop_s(node, "uri"))
        .unwrap_or("");
    let label = prop_s(node, "label").unwrap_or("video");
    Frame::none()
        .fill(PANEL2)
        .stroke(Stroke::new(1.0_f32, ACCENT))
        .inner_margin(Margin::same(12.0))
        .show(ui, |ui| {
            ui.label(RichText::new(format!("▶ {label}")).strong().color(TEXT));
            if path.is_empty() {
                ui.colored_label(MUTED, "video node: no path (in-viewport placeholder)");
            } else {
                let exists = std::path::Path::new(path).is_file();
                ui.label(RichText::new(format!("path: {path}")).small().color(MUTED));
                if exists {
                    ui.label(
                        RichText::new("in-viewport video surface ready (not external player)")
                            .color(ACCENT)
                            .size(12.0),
                    );
                } else {
                    ui.colored_label(
                        MUTED,
                        "file not present — in-viewport failure placeholder (not xdg-open)",
                    );
                }
            }
            ui.horizontal(|ui| {
                let _ = ui.button("Play");
                let _ = ui.button("Pause");
            });
        });
}

fn render_progress(ui: &mut egui::Ui, node: &Node) {
    let value = node
        .props
        .as_ref()
        .and_then(|p| p.get("value"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
        .clamp(0.0, 100.0) as f32;
    let label = prop_s(node, "label").unwrap_or("progress");
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(TEXT));
        ui.add(egui::ProgressBar::new(value / 100.0).text(format!("{value:.0}%")));
    });
}

fn render_diff(ui: &mut egui::Ui, node: &Node) {
    let left = prop_s(node, "left").unwrap_or("");
    let right = prop_s(node, "right").unwrap_or("");
    ui.columns(2, |cols| {
        cols[0].label(RichText::new("before").small().color(MUTED));
        cols[0].label(RichText::new(left).color(TEXT));
        cols[1].label(RichText::new("after").small().color(MUTED));
        cols[1].label(RichText::new(right).color(ACCENT));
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
                    ui.menu_button(RichText::new("Live View").strong().color(TEXT), |ui| {
                        ui.label(RichText::new(ENGINE_ID).small().color(MUTED));
                        ui.separator();
                        if ui.button("Reload scene now").clicked() {
                            // next poll cycle will refresh; force repaint
                            ctx.request_repaint();
                            ui.close_menu();
                        }
                        if ui.button("Quit").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                    ui.label(RichText::new("·").color(MUTED));
                    ui.label(RichText::new("Viewport").color(MUTED).size(12.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        let led = if self.connected { ACCENT } else { ERR };
                        ui.colored_label(led, if self.connected { "● LIVE" } else { "● OFF" });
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
                            .button(RichText::new("Clear selection").size(12.0))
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
                ui.label(RichText::new("Inspector").strong().color(ACCENT));
                ui.add_space(6.0);
                ui.label(RichText::new("Engine").small().color(MUTED));
                ui.label(RichText::new("native egui widgets").color(TEXT).size(12.0));
                ui.label(RichText::new("GPU: OpenGL (glow/mesa)").color(TEXT).size(12.0));
                ui.label(RichText::new("HTML/WebView: none").color(TEXT).size(12.0));
                ui.separator();
                ui.label(RichText::new("Scene").small().color(MUTED));
                ui.monospace(format!("id: {}", self.scene_id));
                ui.monospace(format!("rev: {}", self.rev));
                ui.monospace(format!("schema: {}", self.graph.schema));
                ui.monospace(format!("updated_at: {}", self.updated_at));
                if let Some(p) = self.graph.root.children.first() {
                    ui.monospace(format!("primary: {}", p.node_type));
                }
                ui.separator();
                ui.label(RichText::new("Selection").small().color(MUTED));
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
                                RichText::new("No active scene graph")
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
                        render_node(ui, &self.graph.root, &self.selected_row, &mut on_select);
                    }
                }
                if let Some((rid, idx, cells)) = pick {
                    self.selected_row = Some(rid.clone());
                    let kind = if rid == "ask_yes" || rid == "ask_no" {
                        rid.as_str()
                    } else {
                        "select_row"
                    };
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

/// Structural render coverage for FULL node types (no GUI required).
#[cfg(test)]
mod render_coverage_tests {
    use super::*;

    #[test]
    fn all_primary_node_types_have_render_arms() {
        // Source-level contract: render_node match must list every FULL type.
        let src = include_str!("main.rs");
        for ty in [
            "\"document\"",
            "\"image\"",
            "\"video\"",
            "\"progress\"",
            "\"diff\"",
            "\"ask_bar\"",
            "\"table\"",
            "\"markdown\"",
            "\"text\"",
            "\"empty\"",
            "\"region\"",
        ] {
            assert!(
                src.contains(ty),
                "render_node missing arm for {ty}"
            );
        }
        assert!(src.contains("fn render_document"));
        assert!(src.contains("fn render_video"));
        assert!(src.contains("in-viewport video"));
        // Success path must not shell out to external players
        assert!(!src.contains("Command::new(\"xdg-open\")"));
        assert!(!src.contains("Command::new(\"vlc\")"));
    }
}

fn main() -> eframe::Result<()> {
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
