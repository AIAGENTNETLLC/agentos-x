/* cc-agentos-panel.h
 *
 * AgentOS X · System Update (signed OTA) panel for gnome-control-center fork.
 * GPL-2.0-or-later (same as GNOME Control Center).
 *
 * SPDX-License-Identifier: GPL-2.0-or-later
 */

#pragma once

#include <shell/cc-panel.h>

G_BEGIN_DECLS

#define CC_TYPE_AGENTOS_PANEL (cc_agentos_panel_get_type ())
G_DECLARE_FINAL_TYPE (CcAgentosPanel, cc_agentos_panel, CC, AGENTOS_PANEL, CcPanel)

G_END_DECLS
