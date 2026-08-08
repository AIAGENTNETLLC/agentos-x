//! AgentOS Live View — **native** main viewport process.
//!
//! Product path: eframe/egui window (same stack as `agentos-settings`).
//! Consumes scene graph only via agentx-api live-view routes.
//! **Forbidden as complete:** browser `file://` HTML, epiphany/chrome shell scripts.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, RichText, Sense};
use serde::Deserialize;
use serde_json::Value;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

const BRAND_BG: Color32 = Color32::from_rgb(0x0C, 0x0B, 0x0A);
const BRAND_PANEL: Color32 = Color32::from_rgb(0x16, 0x18, 0x1C);
const BRAND_TEXT: Color32 = Color32::from_rgb(0xE4, 0xE2, 0xE1);
const BRAND_MUTED: Color32 = Color32::from_rgb(0x95, 0x95, 0x95);
const BRAND_MINT: Color32 = Color32::from_rgb(0x3D, 0xF5, 0x9A);
const BRAND_LINE: Color32 = Color32::from_rgb(0x33, 0x33, 0x33);
const BRAND_ROW_HOVER: Color32 = Color32::from_rgb(0x1C, 0x22, 0x20);
const BRAND_ERR: Color32 = Color32::from_rgb(0xFF, 0x8A, 0x80);

const POLL_MS: u64 = 250;
const HEARTBEAT_MS: u64 = 2000;

fn default_api_base() -> String {
    std::env::var("AGENTX_API_BASE").unwrap_or_else(|_| {
        // Desktop production agentx-api (宇/装盘常见 bind)
        if std::env::var("AGENTX_API_BIND_ADDR").is_ok() {
            format!(
                "http://{}",
                std::env::var("AGENTX_API_BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:18086".into())
            )
        } else {
            "http://127.0.0.1:18086".into()
        }
    })
}

#[derive(Debug, Clone, Deserialize)]
struct ActiveResponse {
    ok: Option<bool>,
    scene_id: Option<String>,
    rev: Option<u64>,
    updated_at: Option<u64>,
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
        connected: bool,
    },
    Error(String),
}

struct LiveViewApp {
    api_base: String,
    rx: Receiver<PollMsg>,
    tx_interact: Sender<Value>,
    scene_id: String,
    rev: u64,
    updated_at: u64,
    graph: SceneGraph,
    status: String,
    connected: bool,
    last_error: Option<String>,
    selected_row: Option<String>,
    frame_count: u64,
}

impl LiveViewApp {
    fn new(api_base: String, ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel::<PollMsg>();
        let (tx_interact, rx_interact) = mpsc::channel::<Value>();
        let api_poll = api_base.clone();
        let api_hb = api_base.clone();
        let api_int = api_base.clone();

        // Poll + heartbeat thread
        thread::spawn(move || {
            let agent = ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(2))
                .timeout_read(Duration::from_secs(3))
                .build();
            let mut last_hb = Instant::now() - Duration::from_secs(10);
            loop {
                let url = format!(
                    "{}/api/v1/ax/live-view/active",
                    api_poll.trim_end_matches('/')
                );
                match agent.get(&url).call() {
                    Ok(resp) => match resp.into_json::<ActiveResponse>() {
                        Ok(body) => {
                            if body.ok == Some(false) {
                                let _ = tx.send(PollMsg::Error(
                                    body.error.unwrap_or_else(|| "api ok=false".into()),
                                ));
                            } else if let Some(graph) = body.graph {
                                let _ = tx.send(PollMsg::Snapshot {
                                    scene_id: body.scene_id.unwrap_or_default(),
                                    rev: body.rev.unwrap_or(graph.rev),
                                    updated_at: body.updated_at.unwrap_or(0),
                                    graph,
                                    connected: true,
                                });
                            } else {
                                let _ = tx.send(PollMsg::Error("active response missing graph".into()));
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(PollMsg::Error(format!("json: {e}")));
                        }
                    },
                    Err(e) => {
                        let _ = tx.send(PollMsg::Error(format!("GET active: {e}")));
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

                // drain interactions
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
        });

        Self {
            api_base,
            rx,
            tx_interact,
            scene_id: String::new(),
            rev: 0,
            updated_at: 0,
            graph: SceneGraph::default(),
            status: "connecting…".into(),
            connected: false,
            last_error: None,
            selected_row: None,
            frame_count: 0,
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
                    connected,
                } => {
                    self.scene_id = scene_id;
                    self.rev = rev;
                    self.updated_at = updated_at;
                    self.graph = graph;
                    self.connected = connected;
                    self.last_error = None;
                    self.status = "live".into();
                }
                PollMsg::Error(e) => {
                    self.connected = false;
                    self.last_error = Some(e);
                    self.status = "offline".into();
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
        "/Library/Fonts/Arial Unicode.ttf",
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

fn apply_dark_theme(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BRAND_BG;
    v.window_fill = BRAND_PANEL;
    v.extreme_bg_color = BRAND_PANEL;
    v.faint_bg_color = Color32::from_rgb(0x14, 0x15, 0x16);
    v.override_text_color = Some(BRAND_TEXT);
    v.widgets.noninteractive.fg_stroke.color = BRAND_TEXT;
    v.widgets.inactive.fg_stroke.color = BRAND_TEXT;
    v.widgets.hovered.fg_stroke.color = BRAND_MINT;
    v.widgets.active.fg_stroke.color = BRAND_MINT;
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(0x3D, 0xF5, 0x9A, 40);
    v.selection.stroke.color = BRAND_MINT;
    ctx.set_visuals(v);
}

fn primary_content(graph: &SceneGraph) -> Option<&Node> {
    graph.root.children.first()
}

fn render_markdown(ui: &mut egui::Ui, content: &str) {
    for line in content.lines() {
        let t = line.trim_end();
        if t.starts_with("### ") {
            ui.add_space(6.0);
            ui.label(
                RichText::new(t.trim_start_matches("### ").trim())
                    .size(16.0)
                    .strong()
                    .color(BRAND_TEXT),
            );
        } else if t.starts_with("## ") {
            ui.add_space(8.0);
            ui.label(
                RichText::new(t.trim_start_matches("## ").trim())
                    .size(18.0)
                    .strong()
                    .color(BRAND_MINT),
            );
        } else if t.starts_with("# ") {
            ui.add_space(10.0);
            ui.label(
                RichText::new(t.trim_start_matches("# ").trim())
                    .size(22.0)
                    .strong()
                    .color(BRAND_MINT),
            );
        } else if t.starts_with("> ") {
            ui.horizontal(|ui| {
                ui.colored_label(BRAND_MINT, "│");
                ui.label(RichText::new(t.trim_start_matches("> ").trim()).color(BRAND_MUTED));
            });
        } else if t.starts_with("- ") || t.starts_with("* ") {
            ui.horizontal(|ui| {
                ui.colored_label(BRAND_MINT, "•");
                ui.label(RichText::new(t[2..].trim()).color(BRAND_TEXT));
            });
        } else if t.is_empty() {
            ui.add_space(6.0);
        } else {
            ui.label(RichText::new(t).color(BRAND_TEXT));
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
        ui.colored_label(BRAND_MUTED, "(empty table)");
        return;
    }

    egui::Frame::none()
        .fill(BRAND_PANEL)
        .stroke(egui::Stroke::new(1.0, BRAND_LINE))
        .inner_margin(egui::Margin::same(0.0))
        .show(ui, |ui| {
            egui::Grid::new(format!("lv_table_{}", node.id))
                .num_columns(columns.len())
                .striped(true)
                .min_col_width(80.0)
                .spacing([12.0, 0.0])
                .show(ui, |ui| {
                    for col in &columns {
                        ui.label(
                            RichText::new(col)
                                .strong()
                                .color(BRAND_MINT)
                                .size(13.0),
                        );
                    }
                    ui.end_row();

                    for (i, row) in rows.iter().enumerate() {
                        let rid = row_ids
                            .get(i)
                            .cloned()
                            .unwrap_or_else(|| format!("row_{i}"));
                        let is_sel = selected.as_ref() == Some(&rid);
                        let bg = if is_sel {
                            Color32::from_rgba_unmultiplied(0x3D, 0xF5, 0x9A, 28)
                        } else {
                            Color32::TRANSPARENT
                        };

                        for (ci, cell) in row.iter().enumerate().take(columns.len()) {
                            let text = if ci < row.len() {
                                cell.as_str()
                            } else {
                                ""
                            };
                            let (rect, response) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width().max(80.0), 28.0),
                                Sense::click(),
                            );
                            if response.hovered() || is_sel {
                                ui.painter().rect_filled(
                                    rect.expand2(egui::vec2(4.0, 2.0)),
                                    0.0,
                                    if is_sel { bg } else { BRAND_ROW_HOVER },
                                );
                            }
                            ui.painter().text(
                                rect.left_center() + egui::vec2(6.0, 0.0),
                                egui::Align2::LEFT_CENTER,
                                text,
                                egui::FontId::proportional(13.0),
                                BRAND_TEXT,
                            );
                            if response.clicked() {
                                on_select(rid.clone(), i, row.clone());
                            }
                        }
                        // pad missing cells
                        for _ in row.len()..columns.len() {
                            ui.label("");
                        }
                        ui.end_row();
                    }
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
            render_markdown(ui, content);
        }
        "text" => {
            let content = node
                .props
                .as_ref()
                .and_then(|p| p.get("content"))
                .and_then(|c| c.as_str())
                .unwrap_or("");
            ui.label(RichText::new(content).color(BRAND_TEXT));
        }
        "empty" => {
            let content = node
                .props
                .as_ref()
                .and_then(|p| p.get("content"))
                .and_then(|c| c.as_str())
                .unwrap_or("AgentOS Live View — waiting for agent scene");
            ui.vertical_centered(|ui| {
                ui.add_space(48.0);
                ui.label(RichText::new(content).color(BRAND_MUTED).size(14.0));
            });
        }
        other => {
            ui.colored_label(BRAND_ERR, format!("unsupported node type: {other}"));
            ui.small(format!("id={}", node.id));
        }
    }
}

impl eframe::App for LiveViewApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain();
        self.frame_count = self.frame_count.wrapping_add(1);

        egui::TopBottomPanel::top("lv_header")
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(0x14, 0x15, 0x16))
                    .inner_margin(egui::Margin::symmetric(16.0, 12.0))
                    .stroke(egui::Stroke::new(1.0, BRAND_LINE)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("AgentOS")
                            .strong()
                            .size(15.0)
                            .color(BRAND_TEXT),
                    );
                    ui.add_space(6.0);
                    egui::Frame::none()
                        .fill(Color32::from_rgba_unmultiplied(0x3D, 0xF5, 0x9A, 38))
                        .rounding(egui::Rounding::same(999.0))
                        .inner_margin(egui::Margin::symmetric(8.0, 2.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Live View")
                                    .size(11.0)
                                    .strong()
                                    .color(BRAND_MINT),
                            );
                        });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let st_color = if self.connected {
                            BRAND_MINT
                        } else {
                            BRAND_ERR
                        };
                        ui.label(
                            RichText::new(format!(
                                "rev {} · {} · {}",
                                self.rev,
                                if self.scene_id.is_empty() {
                                    "—"
                                } else {
                                    &self.scene_id
                                },
                                self.status
                            ))
                            .size(12.0)
                            .color(st_color),
                        );
                    });
                });
                if !self.graph.title.is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(&self.graph.title)
                            .size(18.0)
                            .strong()
                            .color(BRAND_TEXT),
                    );
                }
                if let Some(tid) = &self.graph.task_id {
                    ui.label(RichText::new(format!("task: {tid}")).size(11.0).color(BRAND_MUTED));
                }
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(BRAND_BG)
                    .inner_margin(egui::Margin::symmetric(18.0, 16.0)),
            )
            .show(ctx, |ui| {
                if let Some(err) = &self.last_error {
                    ui.colored_label(BRAND_ERR, format!("API: {err}"));
                    ui.label(
                        RichText::new(format!("expect {}/api/v1/ax/live-view/active", self.api_base))
                            .size(11.0)
                            .color(BRAND_MUTED),
                    );
                    ui.add_space(12.0);
                }

                let mut selected = self.selected_row.clone();
                let mut pick: Option<(String, usize, Vec<String>)> = None;
                {
                    let mut on_select = |rid: String, idx: usize, cells: Vec<String>| {
                        pick = Some((rid, idx, cells));
                    };
                    if self.graph.root.id.is_empty() && self.graph.root.children.is_empty() {
                        ui.vertical_centered(|ui| {
                            ui.add_space(64.0);
                            ui.label(
                                RichText::new("Waiting for scene graph…")
                                    .color(BRAND_MUTED)
                                    .size(14.0),
                            );
                            ui.label(
                                RichText::new("Agent drives this viewport via view.* tools")
                                    .color(BRAND_MUTED)
                                    .size(12.0),
                            );
                        });
                    } else {
                        render_node(ui, &self.graph.root, &selected, &mut on_select);
                    }
                }
                if let Some((rid, idx, cells)) = pick {
                    self.selected_row = Some(rid.clone());
                    selected = Some(rid.clone());
                    self.post_interaction(
                        "select_row",
                        &rid,
                        serde_json::json!({
                            "row_index": idx,
                            "cells": cells,
                        }),
                    );
                    let _ = selected;
                }

                if let Some(primary) = primary_content(&self.graph) {
                    ui.add_space(16.0);
                    ui.separator();
                    ui.label(
                        RichText::new(format!(
                            "primary={} · schema={}",
                            primary.node_type,
                            if self.graph.schema.is_empty() {
                                "—"
                            } else {
                                &self.graph.schema
                            }
                        ))
                        .size(11.0)
                        .color(BRAND_MUTED),
                    );
                }
            });

        // keep animating even if idle (live feel)
        ctx.request_repaint_after(Duration::from_millis(POLL_MS));
    }
}

fn main() -> eframe::Result<()> {
    let api_base = default_api_base();
    let title = "AgentOS Live View";
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([720.0, 480.0])
            .with_title(title)
            .with_app_id("net.agentnet.LiveView"),
        ..Default::default()
    };
    eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            install_cjk_fonts(&cc.egui_ctx);
            apply_dark_theme(&cc.egui_ctx);
            let app = LiveViewApp::new(api_base, cc.egui_ctx.clone());
            Ok(Box::new(app))
        }),
    )
}
