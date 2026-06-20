#!/bin/bash
# Configure a COSMIC panel that loads the AgentX applet into the top bar.
#
# 关键修复（2026-06-20）：cosmic-config 的 plugins_center 字段类型是
# Option<Vec<String>>，RON 值必须写成 Some(["<applet-id>"])，
# 不能写裸数组 ["<applet-id>"]。写裸数组会被 cosmic-config 解析失败并
# 重置为 None → panel 加载时拿不到 applet → bar 空白不嵌 applet。
# 同理 plugins_wings 是 Option<(Vec,Vec)>，无翼则写 None。
set -e
CFG=${XDG_CONFIG_HOME:-$HOME/.config}/cosmic
rm -rf "$CFG/com.system76.CosmicPanel" "$CFG/com.system76.CosmicPanel.Panel"
mkdir -p "$CFG/com.system76.CosmicPanel/v1"
mkdir -p "$CFG/com.system76.CosmicPanel.Panel/v1"

# entries 列表
printf "%s" "[\"Panel\"]" > "$CFG/com.system76.CosmicPanel/v1/entries"

P="$CFG/com.system76.CosmicPanel.Panel/v1"
printf "%s" "\"Panel\""      > "$P/name"
printf "%s" "Top"            > "$P/anchor"
printf "%s" "false"          > "$P/anchor_gap"
printf "%s" "Top"            > "$P/layer"
printf "%s" "OnDemand"       > "$P/keyboard_interactivity"
printf "%s" "L"              > "$P/size"
printf "%s" "All"            > "$P/output"
printf "%s" "ThemeDefault"   > "$P/background"
# center: AgentX applet —— 必须 Some([...]) 包裹
printf "%s" "Some([\"net.agentnet.CosmicAppletAgentX\"])" > "$P/plugins_center"
printf "%s" "None"           > "$P/plugins_wings"
printf "%s" "true"           > "$P/expand_to_edges"
printf "%s" "4"              > "$P/padding"
printf "%s" "4"              > "$P/spacing"
printf "%s" "true"           > "$P/exclusive_zone"
printf "%s" "None"           > "$P/autohide"
printf "%s" "0"              > "$P/border_radius"
printf "%s" "0"              > "$P/margin"
printf "%s" "1.0"            > "$P/opacity"
echo "COSMIC panel config written with AgentX applet (plugins_center=Some([...]))"
