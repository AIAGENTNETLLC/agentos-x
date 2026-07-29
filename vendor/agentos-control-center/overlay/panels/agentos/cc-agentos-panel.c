/* cc-agentos-panel.c
 *
 * AgentOS X · System Update panel — D-Bus consumer of `agentos-updated`.
 *
 * Stage 6 (AX-OTA-05) rewrite of the Desktop Control Center system-update page.
 *
 * Contract (settings-panel-system-ota, post-A/B):
 *   - The panel is a thin D-Bus client of `cloud.aiagentnet.UpdateManager`
 *     (the `agentos-updated` system service). It SHALL NOT spawn shell helpers,
 *     SHALL NOT run sudo/pkexec, SHALL NOT write version stamps.
 *   - All OTA state comes from `GetStatus` (polled) and the action methods
 *     `Check` / `Download` / `Install` / `RequestReboot` / `Cancel` /
 *     `GetHistory` / `GetFailureReport`.
 *   - UI text is driven by the `phase` field of `UpdateStatus`:
 *       idle / checking / update_available / downloading / verifying /
 *       preflight / writing_inactive_slot / verifying_inactive_slot /
 *       ready_to_reboot / snapshotting / rebooting / boot_validating /
 *       migrating_data / health_checking / committed / failed /
 *       rollback_pending / rolled_back
 *   - At `ready_to_reboot` the panel shows "下载完成，重启一次完成切换"
 *     (NEVER "升级完成" before reboot).
 *   - During `boot_validating` / `migrating_data` / `health_checking` the
 *     panel shows "正在验证系统..." (NOT premature "完成").
 *   - When `committed`: shows current_slot + current_version + previous_version.
 *   - When `failed` / `rolled_back`: shows last_error_code (localized) +
 *     last_error_message / rollback_reason + a "导出诊断包" button that calls
 *     `GetFailureReport(id)` via D-Bus and shows the result (no shell spawn).
 *
 * SPDX-License-Identifier: GPL-2.0-or-later
 */

#include "config.h"

#include "cc-agentos-panel.h"
#include "cc-agentos-resources.h"

#include <adwaita.h>
#include <gio/gio.h>
#include <glib/gi18n.h>
#include <gtk/gtk.h>
#include <stdlib.h>
#include <string.h>

/* ── D-Bus constants (must match apps/agentos-updated/src/dbus_service.rs) ─ */

#define AGENTOS_UPDATED_BUS_NAME      "cloud.aiagentnet.UpdateManager"
#define AGENTOS_UPDATED_OBJECT_PATH   "/cloud/aiagentnet/UpdateManager"
#define AGENTOS_UPDATED_INTERFACE     "cloud.aiagentnet.UpdateManager"

/* Poll interval for GetStatus while an action is in flight (seconds). */
#define AGENTOS_STATUS_POLL_SEC       2

struct _CcAgentosPanel
{
  CcPanel    parent_instance;

  AdwPreferencesGroup *agentos_ota_group;
  AdwActionRow        *agentos_ota_status_row;
  AdwActionRow        *agentos_ota_progress_row;
  GtkProgressBar      *agentos_ota_progress_bar;
  AdwActionRow        *agentos_ota_current_version_row;   /* running slot + version */
  AdwActionRow        *agentos_ota_target_version_row;    /* target version + size + hw */
  AdwActionRow        *agentos_ota_release_notes_row;     /* release notes from Check */
  AdwActionRow        *agentos_ota_previous_version_row;  /* rollback target */
  AdwActionRow        *agentos_ota_error_row;             /* error_code + message */
  GtkButton           *agentos_ota_diagnostics_button;    /* export diagnostics */
  GtkButton           *agentos_ota_check_button;
  GtkButton           *agentos_ota_apply_button;          /* download + install */
  GtkButton           *agentos_ota_reboot_button;          /* RequestReboot */
  GtkButton           *agentos_ota_cancel_button;           /* Cancel (download only) */

  GDBusProxy *dbus_proxy;     /* proxy to cloud.aiagentnet.UpdateManager */

  /* 重装系统区域 */
  AdwPreferencesGroup *agentos_reinstall_group;
  AdwActionRow        *agentos_reinstall_status_row;
  AdwActionRow        *agentos_reinstall_iso_row;
  GtkButton           *agentos_reinstall_prepare_button;
  GtkButton           *agentos_reinstall_reboot_button;
  gboolean             reinstall_prepared;  /* TRUE after prepare_reinstall succeeds */
  /* 单槽位 + 快照方案新增（设计文档 v2.1 §11.1） */
  AdwActionRow        *agentos_reinstall_wipe_row;        /* 「清空所有数据」开关行 */
  GtkSwitch           *agentos_reinstall_wipe_switch;     /* 全量重装开关 */
  AdwActionRow        *agentos_reinstall_backup_row;      /* 「一键备份到 sda1」行 */
  GtkButton           *agentos_reinstall_backup_button;   /* 触发 backup_to_data_disk */
  AdwActionRow        *agentos_reinstall_rollback_row;    /* 「回滚到升级前版本」行 */
  GtkButton           *agentos_reinstall_rollback_button; /* 触发 request_rollback */
  char                *reinstall_iso_path;                /* 用户选定的 ISO 路径（NULL 则需选择） */

  guint       poll_id;
  gboolean    in_action;      /* TRUE while Download/Install is in flight */
  char       *last_update_id; /* most recent update attempt id (for GetFailureReport */
};

CC_PANEL_REGISTER (CcAgentosPanel, cc_agentos_panel)

/* ── tiny JSON field helpers (no json-glib dep) ─────────────────────── */

static char *
json_extract_string (const char *json,
                     const char *key)
{
  g_autofree char *needle = NULL;
  const char *p;
  GString *out;

  if (json == NULL || key == NULL)
    return NULL;

  needle = g_strdup_printf ("\"%s\"", key);
  p = strstr (json, needle);
  if (p == NULL)
    return NULL;
  p += strlen (needle);
  while (*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r')
    p++;
  if (*p != ':')
    return NULL;
  p++;
  while (*p == ' ' || *p == '\t')
    p++;
  if (*p == 'n' && g_str_has_prefix (p, "null"))
    return NULL;
  if (*p != '"')
    return NULL;
  p++;
  out = g_string_new (NULL);
  while (*p && *p != '"')
    {
      if (*p == '\\' && p[1])
        {
          p++;
          switch (*p)
            {
            case 'n':
              g_string_append_c (out, '\n');
              break;
            case 't':
              g_string_append_c (out, '\t');
              break;
            case '"':
              g_string_append_c (out, '"');
              break;
            case '\\':
              g_string_append_c (out, '\\');
              break;
            default:
              g_string_append_c (out, *p);
              break;
            }
        }
      else
        {
          g_string_append_c (out, *p);
        }
      p++;
    }
  return g_string_free (out, FALSE);
}

static gint64
json_extract_int64 (const char *json,
                    const char *key,
                    gint64      fallback)
{
  g_autofree char *needle = NULL;
  const char *p;
  char *end = NULL;
  gint64 v;

  if (json == NULL)
    return fallback;
  needle = g_strdup_printf ("\"%s\"", key);
  p = strstr (json, needle);
  if (p == NULL)
    return fallback;
  p += strlen (needle);
  while (*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r')
    p++;
  if (*p != ':')
    return fallback;
  p++;
  while (*p == ' ' || *p == '\t')
    p++;
  if (*p == 'n' && g_str_has_prefix (p, "null"))
    return fallback;
  v = g_ascii_strtoll (p, &end, 10);
  if (end == p)
    return fallback;
  return v;
}

static gboolean
json_extract_bool (const char *json,
                   const char *key,
                   gboolean    fallback)
{
  g_autofree char *needle = NULL;
  const char *p;

  if (json == NULL)
    return fallback;
  needle = g_strdup_printf ("\"%s\"", key);
  p = strstr (json, needle);
  if (p == NULL)
    return fallback;
  p += strlen (needle);
  while (*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r')
    p++;
  if (*p != ':')
    return fallback;
  p++;
  while (*p == ' ' || *p == '\t')
    p++;
  if (g_str_has_prefix (p, "true"))
    return TRUE;
  if (g_str_has_prefix (p, "false"))
    return FALSE;
  return fallback;
}

/* ── D-Bus proxy ────────────────────────────────────────────────────── */

static GDBusProxy *
ensure_dbus_proxy (CcAgentosPanel *self,
                   GError        **error)
{
  GDBusProxy *proxy = NULL;

  if (self->dbus_proxy != NULL)
    return self->dbus_proxy;

  proxy = g_dbus_proxy_new_for_bus_sync (
      G_BUS_TYPE_SYSTEM,
      G_DBUS_PROXY_FLAGS_NONE,
      NULL,                          /* GDBusInterfaceInfo */
      AGENTOS_UPDATED_BUS_NAME,
      AGENTOS_UPDATED_OBJECT_PATH,
      AGENTOS_UPDATED_INTERFACE,
      NULL,                          /* GCancellable */
      error);
  if (proxy == NULL)
    return NULL;

  self->dbus_proxy = proxy;
  return proxy;
}

/* Call a method that returns a string (JSON) — sync, for short queries. */
static char *
call_method_string_sync (CcAgentosPanel *self,
                         const char     *method_name,
                         GVariant       *parameters,
                         GError        **error)
{
  GDBusProxy *proxy = NULL;
  g_autoptr(GVariant) reply = NULL;
  g_autoptr(GVariant) child = NULL;
  char *json_str = NULL;

  proxy = ensure_dbus_proxy (self, error);
  if (proxy == NULL)
    return NULL;

  reply = g_dbus_proxy_call_sync (proxy, method_name, parameters,
                                  G_DBUS_CALL_FLAGS_NONE, -1, NULL, error);
  if (reply == NULL)
    return NULL;

  /* D-Bus reply is a tuple; first (and only) child is the JSON string. */
  child = g_variant_get_child_value (reply, 0);
  if (child == NULL)
    return NULL;

  json_str = g_variant_dup_string (child, NULL);
  return json_str;
}

/* Call a method that returns no value — sync, used for quick actions.
 * Returns TRUE on success. */
static gboolean
call_method_void_sync (CcAgentosPanel *self,
                       const char     *method_name,
                       GVariant       *parameters,
                       GError        **error)
{
  GDBusProxy *proxy = NULL;
  g_autoptr(GVariant) reply = NULL;

  proxy = ensure_dbus_proxy (self, error);
  if (proxy == NULL)
    return FALSE;

  reply = g_dbus_proxy_call_sync (proxy, method_name, parameters,
                                  G_DBUS_CALL_FLAGS_NONE, -1, NULL, error);
  return reply != NULL;
}

/* ── phase → localized human message ─────────────────────────────────── */

static const char *
phase_to_message (const char *phase)
{
  if (phase == NULL || *phase == '\0')
    return _("空闲");

  if (g_strcmp0 (phase, "idle") == 0)
    return _("空闲");
  if (g_strcmp0 (phase, "checking") == 0)
    return _("正在检查更新…");
  if (g_strcmp0 (phase, "update_available") == 0)
    return _("有可用更新");
  if (g_strcmp0 (phase, "downloading") == 0)
    return _("正在下载更新…");
  if (g_strcmp0 (phase, "verifying") == 0)
    return _("正在验证签名…");
  if (g_strcmp0 (phase, "preflight") == 0)
    return _("正在准备安装…");
  if (g_strcmp0 (phase, "writing_inactive_slot") == 0)
    return _("正在写入备用槽位…");
  if (g_strcmp0 (phase, "verifying_inactive_slot") == 0)
    return _("正在校验备用槽位…");
  if (g_strcmp0 (phase, "ready_to_reboot") == 0)
    /* SubTask 15.2: download complete, one reboot to switch — NOT "升级完成". */
    return _("下载完成，重启一次完成切换");
  if (g_strcmp0 (phase, "snapshotting") == 0)
    return _("正在创建数据快照…");
  if (g_strcmp0 (phase, "rebooting") == 0)
    return _("正在重启…");
  if (g_strcmp0 (phase, "boot_validating") == 0)
    /* SubTask 15.3: post-reboot validation — NOT premature "完成". */
    return _("正在验证系统…");
  if (g_strcmp0 (phase, "migrating_data") == 0)
    return _("正在验证系统…");
  if (g_strcmp0 (phase, "health_checking") == 0)
    return _("正在验证系统…");
  if (g_strcmp0 (phase, "committed") == 0)
    return _("升级已完成");
  if (g_strcmp0 (phase, "failed") == 0)
    return _("更新未完成");
  if (g_strcmp0 (phase, "rollback_pending") == 0)
    return _("正在回滚…");
  if (g_strcmp0 (phase, "rolled_back") == 0)
    return _("已回滚到上一可用版本");

  return _("正在更新…");
}

/* Map an UpdateErrorCode kebab-case string to a localized message.
 * (codes from crates/agentos-update-core/src/error.rs::UpdateErrorCode::as_str) */
static const char *
error_code_to_message (const char *code)
{
  if (code == NULL || *code == '\0')
    return _("未知错误");

  if (g_strcmp0 (code, "ok") == 0)
    return _("无错误");
  if (g_strcmp0 (code, "unknown") == 0)
    return _("未知错误");
  if (g_strcmp0 (code, "cancelled") == 0)
    return _("更新已取消");
  if (g_strcmp0 (code, "timeout") == 0)
    return _("操作超时");
  if (g_strcmp0 (code, "network-unreachable") == 0)
    return _("网络不可用");
  if (g_strcmp0 (code, "download-interrupted") == 0)
    return _("下载中断");
  if (g_strcmp0 (code, "download-checksum-mismatch") == 0)
    return _("下载校验失败");
  if (g_strcmp0 (code, "channel-manifest-signature-invalid") == 0)
    return _("通道签名无效");
  if (g_strcmp0 (code, "bundle-signature-invalid") == 0)
    return _("升级包签名无效");
  if (g_strcmp0 (code, "downgrade-rejected") == 0)
    return _("不允许降级");
  if (g_strcmp0 (code, "edition-mismatch") == 0)
    return _("版本类型不匹配");
  if (g_strcmp0 (code, "arch-mismatch") == 0)
    return _("架构不匹配");
  if (g_strcmp0 (code, "hardware-class-mismatch") == 0)
    return _("硬件类型不匹配");
  if (g_strcmp0 (code, "bootloader-version-too-low") == 0)
    return _("Bootloader 版本过低");
  if (g_strcmp0 (code, "data-schema-range-mismatch") == 0)
    return _("数据 schema 范围不匹配");
  if (g_strcmp0 (code, "insufficient-space") == 0)
    return _("磁盘空间不足");
  if (g_strcmp0 (code, "power-supply-unstable") == 0)
    return _("供电不稳定");
  if (g_strcmp0 (code, "disk-health-poor") == 0)
    return _("磁盘健康状态差");
  if (g_strcmp0 (code, "snapshot-capability-missing") == 0)
    return _("缺少快照能力");
  if (g_strcmp0 (code, "service-not-quiescable") == 0)
    return _("服务无法静默");
  if (g_strcmp0 (code, "unsupported-etc-drift") == 0)
    return _("存在未登记的 /etc 修改");
  if (g_strcmp0 (code, "inactive-slot-write-failed") == 0)
    return _("写入备用槽位失败");
  if (g_strcmp0 (code, "inactive-slot-verify-failed") == 0)
    return _("校验备用槽位失败");
  if (g_strcmp0 (code, "boot-entry-write-failed") == 0)
    return _("写入启动项失败");
  if (g_strcmp0 (code, "boot-validation-failed") == 0)
    return _("启动验证失败");
  if (g_strcmp0 (code, "kernel-panic") == 0)
    return _("内核 panic");
  if (g_strcmp0 (code, "initramfs-mount-failed") == 0)
    return _("initramfs 挂载失败");
  if (g_strcmp0 (code, "systemd-unit-timeout") == 0)
    return _("系统服务超时");
  if (g_strcmp0 (code, "migration-failed") == 0)
    return _("数据迁移失败");
  if (g_strcmp0 (code, "pg-checkpoint-failed") == 0)
    return _("PostgreSQL checkpoint 失败");
  if (g_strcmp0 (code, "schema-mismatch") == 0)
    return _("数据 schema 不匹配");
  if (g_strcmp0 (code, "snapshot-failed") == 0)
    return _("创建快照失败");
  if (g_strcmp0 (code, "health-gate-failed") == 0)
    return _("健康检查失败");
  if (g_strcmp0 (code, "agentx-health-failed") == 0)
    return _("AgentX 健康检查失败");
  if (g_strcmp0 (code, "ui-health-failed") == 0)
    return _("UI 健康检查失败");
  if (g_strcmp0 (code, "security-gate-failed") == 0)
    return _("安全检查失败");
  if (g_strcmp0 (code, "rollback-failed") == 0)
    return _("回滚失败");
  if (g_strcmp0 (code, "both-slots-unbootable") == 0)
    return _("两个槽位均不可启动");

  return _("未知错误");
}

/* SlotName (snake_case from serde) → localized label. */
static const char *
slot_name_label (const char *slot)
{
  if (slot == NULL)
    return "—";
  if (g_strcmp0 (slot, "rootfs_a") == 0)
    return "A";
  if (g_strcmp0 (slot, "rootfs_b") == 0)
    return "B";
  return slot;
}

/* ── UI helpers ──────────────────────────────────────────────────────── */

static void
agentos_ota_set_status (CcAgentosPanel *self,
                        const char     *subtitle)
{
  if (self->agentos_ota_status_row == NULL)
    return;
  adw_action_row_set_subtitle (self->agentos_ota_status_row,
                               subtitle && *subtitle ? subtitle : _("空闲"));
}

static void
agentos_ota_set_progress (CcAgentosPanel *self,
                          gboolean        visible,
                          double          fraction,
                          const char     *text)
{
  if (self->agentos_ota_progress_bar == NULL)
    return;

  fraction = CLAMP (fraction, 0.0, 1.0);

  gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_progress_bar), visible);
  if (self->agentos_ota_progress_row)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_progress_row), visible);

  if (!visible)
    {
      gtk_progress_bar_set_fraction (self->agentos_ota_progress_bar, 0);
      gtk_progress_bar_set_text (self->agentos_ota_progress_bar, "");
      return;
    }

  gtk_progress_bar_set_fraction (self->agentos_ota_progress_bar, fraction);
  gtk_progress_bar_set_show_text (self->agentos_ota_progress_bar, TRUE);
  gtk_progress_bar_set_text (self->agentos_ota_progress_bar,
                             text && *text ? text : "");
}

static void
set_busy (CcAgentosPanel *self,
          gboolean        busy)
{
  if (self->agentos_ota_check_button)
    gtk_widget_set_sensitive (GTK_WIDGET (self->agentos_ota_check_button), !busy);
  if (self->agentos_ota_apply_button)
    gtk_widget_set_sensitive (GTK_WIDGET (self->agentos_ota_apply_button), !busy);
  if (self->agentos_ota_reboot_button)
    gtk_widget_set_sensitive (GTK_WIDGET (self->agentos_ota_reboot_button), !busy);
  if (self->agentos_ota_cancel_button)
    /* Cancel is only meaningful while a download is in flight. */
    gtk_widget_set_sensitive (GTK_WIDGET (self->agentos_ota_cancel_button),
                              busy && self->in_action);
  if (self->agentos_ota_diagnostics_button)
    gtk_widget_set_sensitive (GTK_WIDGET (self->agentos_ota_diagnostics_button), !busy);
}

/* Style the apply button: accent (suggested-action) only when an update is
 * available or retryable; neutral gray otherwise. */
static void
agentos_ota_style_apply_button (CcAgentosPanel *self,
                                const char     *phase,
                                gboolean        update_available)
{
  GtkWidget *w;
  gboolean suggested = FALSE;

  if (self->agentos_ota_apply_button == NULL)
    return;
  w = GTK_WIDGET (self->agentos_ota_apply_button);

  if (phase != NULL)
    {
      if (g_strcmp0 (phase, "committed") == 0
          || g_strcmp0 (phase, "idle") == 0
          || g_strcmp0 (phase, "rolled_back") == 0)
        suggested = FALSE;
      else if (g_strcmp0 (phase, "failed") == 0
               || g_strcmp0 (phase, "rollback_pending") == 0)
        suggested = TRUE; /* retry */
      else if (g_strcmp0 (phase, "ready_to_reboot") == 0)
        suggested = FALSE; /* reboot button takes over */
      else
        suggested = update_available;
    }
  else
    suggested = update_available;

  if (suggested)
    gtk_widget_add_css_class (w, "suggested-action");
  else
    gtk_widget_remove_css_class (w, "suggested-action");
}

/* Show/hide the reboot button. Only relevant at ready_to_reboot. */
static void
agentos_ota_update_reboot_button (CcAgentosPanel *self,
                                  const char     *phase)
{
  gboolean show = FALSE;

  if (self->agentos_ota_reboot_button == NULL)
    return;

  if (phase != NULL && g_strcmp0 (phase, "ready_to_reboot") == 0)
    show = TRUE;

  gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_reboot_button), show);
}

/* Show/hide the cancel button. Only meaningful during downloading. */
static void
agentos_ota_update_cancel_button (CcAgentosPanel *self,
                                  const char     *phase)
{
  gboolean show = FALSE;

  if (self->agentos_ota_cancel_button == NULL)
    return;

  if (phase != NULL && g_strcmp0 (phase, "downloading") == 0)
    show = TRUE;

  gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_cancel_button), show);
}

/* Show/hide the diagnostics button + error row. Only when failed/rolled_back. */
static void
agentos_ota_update_error_visibility (CcAgentosPanel *self,
                                     const char     *phase)
{
  gboolean show = FALSE;

  if (phase != NULL
      && (g_strcmp0 (phase, "failed") == 0
          || g_strcmp0 (phase, "rolled_back") == 0
          || g_strcmp0 (phase, "rollback_pending") == 0))
    show = TRUE;

  if (self->agentos_ota_error_row)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_error_row), show);
  if (self->agentos_ota_diagnostics_button)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_diagnostics_button), show);
}

/* Show/hide the previous-version row. Only meaningful when committed. */
static void
agentos_ota_update_previous_version_visibility (CcAgentosPanel *self,
                                                const char     *phase,
                                                const char     *previous_version)
{
  gboolean show = FALSE;

  if (phase != NULL && g_strcmp0 (phase, "committed") == 0
      && previous_version != NULL && *previous_version != '\0')
    show = TRUE;

  if (self->agentos_ota_previous_version_row)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_previous_version_row), show);
}

/* Convert bytes to a human-readable string like "1.2 GiB" or "340 MiB". */
static char *
format_size (guint64 bytes)
{
  if (bytes >= (guint64) 1024 * 1024 * 1024)
    return g_strdup_printf ("%.1f GiB", bytes / ((gdouble) 1024 * 1024 * 1024));
  if (bytes >= 1024 * 1024)
    return g_strdup_printf ("%.1f MiB", bytes / ((gdouble) 1024 * 1024));
  if (bytes >= 1024)
    return g_strdup_printf ("%.1f KiB", bytes / (gdouble) 1024);
  return g_strdup_printf ("%llu B", (unsigned long long) bytes);
}

/* ── apply UpdateStatus JSON to UI ───────────────────────────────────── */

static void
apply_update_status (CcAgentosPanel *self,
                     const char     *json)
{
  g_autofree char *phase = NULL;
  g_autofree char *current_version = NULL;
  g_autofree char *target_version = NULL;
  g_autofree char *previous_version = NULL;
  g_autofree char *current_slot = NULL;
  g_autofree char *target_slot = NULL;
  g_autofree char *last_error_code = NULL;
  g_autofree char *last_error_message = NULL;
  g_autofree char *rollback_reason = NULL;
  g_autofree char *human = NULL;
  g_autofree char *progress_text = NULL;
  gint64 bytes_total = 0;
  gint64 bytes_done = 0;
  gdouble progress_frac = 0.0;
  gboolean bar_visible = FALSE;
  gboolean reboot_required = FALSE;
  gboolean terminal = FALSE;

  if (json == NULL || *json == '\0')
    return;

  phase = json_extract_string (json, "phase");
  current_version = json_extract_string (json, "current_version");
  target_version = json_extract_string (json, "target_version");
  previous_version = json_extract_string (json, "previous_version");
  current_slot = json_extract_string (json, "current_slot");
  target_slot = json_extract_string (json, "target_slot");
  last_error_code = json_extract_string (json, "last_error_code");
  last_error_message = json_extract_string (json, "last_error_message");
  rollback_reason = json_extract_string (json, "rollback_reason");
  bytes_total = json_extract_int64 (json, "bytes_total", -1);
  bytes_done = json_extract_int64 (json, "bytes_done", -1);
  reboot_required = json_extract_bool (json, "reboot_required", FALSE);

  /* SubTask 15.1: always show current version + slot. */
  if (self->agentos_ota_current_version_row)
    {
      g_autofree char *sub = NULL;
      if (current_version != NULL && current_slot != NULL)
        sub = g_strdup_printf ("%s · 槽位 %s",
                                current_version,
                                slot_name_label (current_slot));
      else if (current_version != NULL)
        sub = g_strdup (current_version);
      else
        sub = g_strdup (_("未知"));
      adw_action_row_set_subtitle (self->agentos_ota_current_version_row, sub);
    }

  /* SubTask 15.1: target version + size + hardware class (only if target known). */
  if (self->agentos_ota_target_version_row)
    {
      gboolean has_target = (target_version != NULL && *target_version != '\0');
      gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_target_version_row),
                              has_target);
      if (has_target)
        {
          g_autofree char *sub = NULL;
          if (bytes_total > 0)
            {
              g_autofree char *size_str = format_size ((guint64) bytes_total);
              sub = g_strdup_printf ("%s · %s", target_version, size_str);
            }
          else
            sub = g_strdup (target_version);
          adw_action_row_set_subtitle (self->agentos_ota_target_version_row, sub);
        }
    }

  /* SubTask 15.4: previous_version row visible only when committed. */
  if (self->agentos_ota_previous_version_row)
    {
      gboolean show = (g_strcmp0 (phase, "committed") == 0
                       && previous_version != NULL && *previous_version != '\0');
      gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_previous_version_row),
                              show);
      if (show)
        adw_action_row_set_subtitle (self->agentos_ota_previous_version_row,
                                     previous_version);
    }

  /* SubTask 15.2: progress bar bound to bytes_done / bytes_total.
   * phase drives the progress text; no fake `while (i++<100) sleep(1)` loops. */
  if (phase != NULL)
    {
      if (g_strcmp0 (phase, "downloading") == 0
          && bytes_total > 0 && bytes_done >= 0)
        {
          progress_frac = (gdouble) bytes_done / (gdouble) bytes_total;
          bar_visible = TRUE;
          {
            g_autofree char *done_str = format_size ((guint64) bytes_done);
            g_autofree char *total_str = format_size ((guint64) bytes_total);
            progress_text = g_strdup_printf (_("下载中 %s / %s"),
                                              done_str, total_str);
          }
        }
      else if (g_strcmp0 (phase, "verifying") == 0
               || g_strcmp0 (phase, "preflight") == 0
               || g_strcmp0 (phase, "writing_inactive_slot") == 0
               || g_strcmp0 (phase, "verifying_inactive_slot") == 0
               || g_strcmp0 (phase, "snapshotting") == 0
               || g_strcmp0 (phase, "boot_validating") == 0
               || g_strcmp0 (phase, "migrating_data") == 0
               || g_strcmp0 (phase, "health_checking") == 0
               || g_strcmp0 (phase, "rebooting") == 0
               || g_strcmp0 (phase, "rollback_pending") == 0)
        {
          /* Indeterminate phases: pulse the bar. */
          bar_visible = TRUE;
          progress_frac = 0.0;
          progress_text = g_strdup (phase_to_message (phase));
        }
      else if (g_strcmp0 (phase, "ready_to_reboot") == 0)
        {
          /* SubTask 15.2: download complete, one reboot to switch. */
          bar_visible = TRUE;
          progress_frac = 1.0;
          progress_text = g_strdup (phase_to_message (phase));
        }
      else if (g_strcmp0 (phase, "committed") == 0)
        {
          bar_visible = FALSE;
          progress_frac = 1.0;
        }
      else if (g_strcmp0 (phase, "failed") == 0
               || g_strcmp0 (phase, "rolled_back") == 0)
        {
          bar_visible = FALSE;
          progress_frac = 0.0;
        }
      else
        {
          bar_visible = FALSE;
        }
    }

  if (bar_visible)
    {
      if (progress_frac == 0.0)
        {
          /* Indeterminate — pulse. */
          gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_progress_bar), TRUE);
          if (self->agentos_ota_progress_row)
            gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_progress_row), TRUE);
          gtk_progress_bar_pulse (self->agentos_ota_progress_bar);
          gtk_progress_bar_set_show_text (self->agentos_ota_progress_bar, TRUE);
          gtk_progress_bar_set_text (self->agentos_ota_progress_bar,
                                     progress_text ? progress_text : "");
        }
      else
        {
          agentos_ota_set_progress (self, TRUE, progress_frac,
                                    progress_text ? progress_text : NULL);
        }
    }
  else
    {
      agentos_ota_set_progress (self, FALSE, 0.0, NULL);
    }

  /* SubTask 15.5: error row + diagnostics button visibility. */
  agentos_ota_update_error_visibility (self, phase);
  if (self->agentos_ota_error_row
      && (g_strcmp0 (phase, "failed") == 0
          || g_strcmp0 (phase, "rolled_back") == 0
          || g_strcmp0 (phase, "rollback_pending") == 0))
    {
      g_autofree char *err_sub = NULL;
      const char *code_msg = error_code_to_message (last_error_code);
      const char *detail = NULL;
      if (last_error_message != NULL && *last_error_message != '\0')
        detail = last_error_message;
      else if (rollback_reason != NULL && *rollback_reason != '\0')
        detail = rollback_reason;
      else
        detail = code_msg;
      err_sub = g_strdup_printf ("%s — %s", code_msg, detail);
      adw_action_row_set_subtitle (self->agentos_ota_error_row, err_sub);
    }

  /* SubTask 15.4: previous version row visibility. */
  agentos_ota_update_previous_version_visibility (self, phase, previous_version);

  /* SubTask 15.2 + 15.3: status row message is phase-driven, never "升级完成"
   * before reboot, never "完成" during boot_validating. */
  human = g_strdup (phase_to_message (phase));
  agentos_ota_set_status (self, human);

  /* Reboot + cancel button visibility. */
  agentos_ota_update_reboot_button (self, phase);
  agentos_ota_update_cancel_button (self, phase);

  /* Apply button styling. */
  agentos_ota_style_apply_button (self, phase,
                                  target_version != NULL && *target_version != '\0');

  /* Terminal states stop the busy spinner. */
  if (phase != NULL
      && (g_strcmp0 (phase, "committed") == 0
          || g_strcmp0 (phase, "failed") == 0
          || g_strcmp0 (phase, "rolled_back") == 0))
    {
      terminal = TRUE;
      self->in_action = FALSE;
    }

  if (terminal)
    set_busy (self, FALSE);
  else if (phase != NULL && self->in_action)
    set_busy (self, TRUE);
}

/* ── status polling ─────────────────────────────────────────────────── */

static gboolean
poll_status_once (gpointer data)
{
  CcAgentosPanel *self = data;
  g_autoptr(GError) err = NULL;
  g_autofree char *json = NULL;

  if (self->dbus_proxy == NULL)
    {
      /* Try to (re)connect on first poll or after a disconnect. */
      g_autoptr(GError) proxy_err = NULL;
      if (ensure_dbus_proxy (self, &proxy_err) == NULL)
        {
          agentos_ota_set_status (self, _("更新服务不可用"));
          return G_SOURCE_CONTINUE;
        }
    }

  json = call_method_string_sync (self, "GetStatus", NULL, &err);
  if (json == NULL)
    {
      /* Daemon may be briefly unreachable during restart; keep polling. */
      return G_SOURCE_CONTINUE;
    }

  apply_update_status (self, json);
  return G_SOURCE_CONTINUE;
}

static gboolean
poll_status_idle_once (gpointer data)
{
  poll_status_once (data);
  return G_SOURCE_REMOVE;
}

static void
stop_poll (CcAgentosPanel *self)
{
  if (self->poll_id != 0)
    {
      g_source_remove (self->poll_id);
      self->poll_id = 0;
    }
}

static void
start_poll (CcAgentosPanel *self)
{
  stop_poll (self);
  self->poll_id = g_timeout_add_seconds (AGENTOS_STATUS_POLL_SEC,
                                         poll_status_once, self);
}

/* ── async D-Bus call completion (Download / Install / RequestReboot /
 *                              Cancel / Check) ──────────────────────── */

typedef struct
{
  CcAgentosPanel *self;
  char           *method_name;   /* for error messages */
  char           *expected_phase;/* phase to set while in flight */
} AsyncCallCtx;

static void
async_call_ctx_free (AsyncCallCtx *ctx)
{
  if (ctx == NULL)
    return;
  g_clear_pointer (&ctx->method_name, g_free);
  g_clear_pointer (&ctx->expected_phase, g_free);
  g_free (ctx);
}

static void
on_void_method_done (GObject      *source,
                     GAsyncResult *res,
                     gpointer      user_data)
{
  AsyncCallCtx *ctx = user_data;
  CcAgentosPanel *self = ctx->self;
  g_autoptr(GError) err = NULL;
  g_autoptr(GVariant) reply = NULL;

  reply = g_dbus_proxy_call_finish (G_DBUS_PROXY (source), res, &err);
  if (reply == NULL)
    {
      g_autofree char *msg = NULL;
      g_autofree char *err_msg = err ? g_strdup (err->message) : g_strdup ("unknown");
      msg = g_strdup_printf (_("操作失败：%s"), err_msg);
      agentos_ota_set_status (self, msg);
      /* Refresh status from the daemon so the UI reflects the failure phase. */
      poll_status_once (self);
    }
  else
    {
      /* Method succeeded — refresh status immediately to pick up the new phase. */
      poll_status_once (self);
    }

  /* For Download/Install the daemon keeps running the operation in the
   * background after the D-Bus call returns; the poll loop will track
   * progress until a terminal phase is reached. */
  self->in_action = FALSE;
  set_busy (self, FALSE);
  async_call_ctx_free (ctx);
}

static void
on_check_done (GObject      *source,
               GAsyncResult *res,
               gpointer      user_data)
{
  AsyncCallCtx *ctx = user_data;
  CcAgentosPanel *self = ctx->self;
  g_autoptr(GError) err = NULL;
  g_autoptr(GVariant) reply = NULL;
  g_autoptr(GVariant) child = NULL;
  g_autofree char *json_str = NULL;

  reply = g_dbus_proxy_call_finish (G_DBUS_PROXY (source), res, &err);
  if (reply == NULL)
    {
      g_autofree char *err_msg = err ? g_strdup (err->message) : g_strdup ("unknown");
      g_autofree char *msg = g_strdup_printf (_("检查更新失败：%s"), err_msg);
      agentos_ota_set_status (self, msg);
      self->in_action = FALSE;
      set_busy (self, FALSE);
      async_call_ctx_free (ctx);
      return;
    }

  child = g_variant_get_child_value (reply, 0);
  if (child == NULL)
    {
      agentos_ota_set_status (self, _("检查更新失败：空响应"));
      self->in_action = FALSE;
      set_busy (self, FALSE);
      async_call_ctx_free (ctx);
      return;
    }

  json_str = g_variant_dup_string (child, NULL);

  /* UpdateInfo JSON. Show target version, size, release notes, hardware_class.
   * Empty version / legacy "1.0.0-placeholder" = no usable target (channel empty/withdrawn). */
  if (self->agentos_ota_target_version_row)
    {
      g_autofree char *ver = json_extract_string (json_str, "version");
      g_autofree char *hw = json_extract_string (json_str, "hardware_class");
      g_autofree char *notes = json_extract_string (json_str, "release_notes");
      gint64 size = json_extract_int64 (json_str, "size_bytes", 0);
      g_autofree char *sub = NULL;
      gboolean has_target = (ver != NULL && *ver != '\0'
                             && g_strcmp0 (ver, "1.0.0-placeholder") != 0
                             && size > 0);
      gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_target_version_row),
                              has_target);
      if (has_target)
        {
          if (hw != NULL && *hw != '\0')
            {
              g_autofree char *size_str = format_size ((guint64) size);
              sub = g_strdup_printf ("%s · %s · %s", ver, size_str, hw);
            }
          else
            {
              g_autofree char *size_str = format_size ((guint64) size);
              sub = g_strdup_printf ("%s · %s", ver, size_str);
            }
          adw_action_row_set_subtitle (self->agentos_ota_target_version_row, sub);
          agentos_ota_set_status (self, _("发现可用更新"));
        }
      else
        {
          if (notes != NULL && *notes != '\0')
            agentos_ota_set_status (self, notes);
          else
            agentos_ota_set_status (self, _("当前无可用更新"));
        }
    }

  if (self->agentos_ota_release_notes_row)
    {
      g_autofree char *notes = json_extract_string (json_str, "release_notes");
      gboolean has_notes = (notes != NULL && *notes != '\0');
      gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_release_notes_row),
                              has_notes);
      if (has_notes)
        adw_action_row_set_subtitle (self->agentos_ota_release_notes_row, notes);
    }

  /* If a target version is present, the daemon's GetStatus will reflect
   * `update_available` phase; refresh once to sync. */
  poll_status_once (self);

  self->in_action = FALSE;
  set_busy (self, FALSE);
  async_call_ctx_free (ctx);
}

static void
on_get_failure_report_done (GObject      *source,
                             GAsyncResult *res,
                             gpointer      user_data)
{
  AsyncCallCtx *ctx = user_data;
  CcAgentosPanel *self = ctx->self;
  g_autoptr(GError) err = NULL;
  g_autoptr(GVariant) reply = NULL;
  g_autoptr(GVariant) child = NULL;
  g_autofree char *json_str = NULL;
  g_autofree char *report_id = NULL;
  g_autofree char *err_code = NULL;
  g_autofree char *err_msg = NULL;
  g_autofree char *details = NULL;
  g_autofree char *phase = NULL;
  g_autofree char *timestamp = NULL;
  GtkWindow *toplevel = NULL;
  GtkWidget *dialog = NULL;
  GtkMessageType msg_type = GTK_MESSAGE_INFO;

  reply = g_dbus_proxy_call_finish (G_DBUS_PROXY (source), res, &err);
  if (reply == NULL)
    {
      g_autofree char *err_text = err ? g_strdup (err->message) : g_strdup ("unknown");
      g_autofree char *msg = g_strdup_printf (_("导出诊断包失败：%s"), err_text);
      agentos_ota_set_status (self, msg);
      self->in_action = FALSE;
      set_busy (self, FALSE);
      async_call_ctx_free (ctx);
      return;
    }

  child = g_variant_get_child_value (reply, 0);
  if (child == NULL)
    {
      agentos_ota_set_status (self, _("导出诊断包失败：空响应"));
      self->in_action = FALSE;
      set_busy (self, FALSE);
      async_call_ctx_free (ctx);
      return;
    }

  json_str = g_variant_dup_string (child, NULL);

  report_id = json_extract_string (json_str, "id");
  err_code = json_extract_string (json_str, "error_code");
  err_msg = json_extract_string (json_str, "error_message");
  details = json_extract_string (json_str, "details");
  phase = json_extract_string (json_str, "phase");
  timestamp = json_extract_string (json_str, "timestamp");

  /* SubTask 15.5: display the diagnostic report path / details to the user.
   * The FailureReport `details` field carries the path or extended diagnostics
   * from the daemon — we surface it verbatim (the daemon already scrubs
   * secrets per the脱敏 contract). */
  toplevel = GTK_WINDOW (gtk_widget_get_root (GTK_WIDGET (self)));
  if (toplevel == NULL)
    {
      agentos_ota_set_status (self, details && *details ? details
                                                  : _("诊断报告已生成"));
      self->in_action = FALSE;
      set_busy (self, FALSE);
      async_call_ctx_free (ctx);
      return;
    }

  dialog = gtk_message_dialog_new (toplevel,
                                   GTK_DIALOG_MODAL | GTK_DIALOG_DESTROY_WITH_PARENT,
                                   msg_type,
                                   GTK_BUTTONS_CLOSE,
                                   "%s", _("诊断报告"));

  {
    g_autoptr(GString) body = g_string_new (NULL);
    g_string_append_printf (body, _("更新 ID：%s\n"),
                            report_id ? report_id : "—");
    if (phase != NULL)
      g_string_append_printf (body, _("阶段：%s\n"), phase);
    if (err_code != NULL)
      g_string_append_printf (body, _("错误码：%s (%s)\n"),
                              err_code, error_code_to_message (err_code));
    if (err_msg != NULL && *err_msg != '\0')
      g_string_append_printf (body, _("错误信息：%s\n"), err_msg);
    if (timestamp != NULL)
      g_string_append_printf (body, _("时间：%s\n"), timestamp);
    if (details != NULL && *details != '\0')
      {
        g_string_append_c (body, '\n');
        g_string_append (body, details);
      }
    gtk_message_dialog_format_secondary_text (GTK_MESSAGE_DIALOG (dialog),
                                              "%s", body->str);
  }

  gtk_window_present (GTK_WINDOW (dialog));
  g_signal_connect (dialog, "response",
                    G_CALLBACK (gtk_window_destroy), NULL);

  self->in_action = FALSE;
  set_busy (self, FALSE);
  async_call_ctx_free (ctx);
}

/* ── template callbacks ──────────────────────────────────────────────── */

static void
on_agentos_ota_check_clicked (CcAgentosPanel *self)
{
  GDBusProxy *proxy = NULL;
  g_autoptr(GError) err = NULL;
  AsyncCallCtx *ctx = NULL;

  proxy = ensure_dbus_proxy (self, &err);
  if (proxy == NULL)
    {
      g_autofree char *msg = g_strdup_printf (_("无法连接到更新服务：%s"),
                                              err ? err->message : _("未知"));
      agentos_ota_set_status (self, msg);
      return;
    }

  self->in_action = TRUE;
  set_busy (self, TRUE);
  agentos_ota_set_status (self, _("正在检查更新…"));

  ctx = g_new0 (AsyncCallCtx, 1);
  ctx->self = self;
  ctx->method_name = g_strdup ("Check");
  ctx->expected_phase = g_strdup ("checking");

  g_dbus_proxy_call (proxy, "Check",
                     g_variant_new ("(s)", ""),
                     G_DBUS_CALL_FLAGS_NONE, -1, NULL,
                     on_check_done, ctx);
}

static void
on_agentos_ota_apply_clicked (CcAgentosPanel *self)
{
  /* SubTask 15.2: download + install via D-Bus. The daemon drives the actual
   * state machine; the panel polls GetStatus for real progress.
   * NO sudo/pkexec/sh, NO fake progress loop. */
  GDBusProxy *proxy = NULL;
  g_autoptr(GError) err = NULL;
  AsyncCallCtx *ctx = NULL;

  proxy = ensure_dbus_proxy (self, &err);
  if (proxy == NULL)
    {
      g_autofree char *msg = g_strdup_printf (_("无法连接到更新服务：%s"),
                                              err ? err->message : _("未知"));
      agentos_ota_set_status (self, msg);
      return;
    }

  self->in_action = TRUE;
  set_busy (self, TRUE);
  agentos_ota_set_status (self, _("正在下载更新…"));
  agentos_ota_set_progress (self, TRUE, 0.0, _("正在下载更新…"));

  /* Trigger Download via D-Bus; the daemon handles verify+preflight+install
   * in sequence as part of the install pipeline. The poll loop picks up the
   * phase transitions (downloading → verifying → preflight →
   * writing_inactive_slot → verifying_inactive_slot → ready_to_reboot). */
  ctx = g_new0 (AsyncCallCtx, 1);
  ctx->self = self;
  ctx->method_name = g_strdup ("Download");
  ctx->expected_phase = g_strdup ("downloading");

  g_dbus_proxy_call (proxy, "Download",
                     g_variant_new ("(s)", ""),
                     G_DBUS_CALL_FLAGS_NONE, -1, NULL,
                     on_void_method_done, ctx);

  start_poll (self);
}

static void
on_agentos_ota_reboot_clicked (CcAgentosPanel *self)
{
  /* SubTask 15.2: only valid at ready_to_reboot. Triggers RequestReboot via
   * D-Bus; the daemon coordinates with systemd to reboot into the new slot.
   * After reboot, the panel will show "正在验证系统..." (boot_validating). */
  GDBusProxy *proxy = NULL;
  g_autoptr(GError) err = NULL;
  AsyncCallCtx *ctx = NULL;

  proxy = ensure_dbus_proxy (self, &err);
  if (proxy == NULL)
    {
      g_autofree char *msg = g_strdup_printf (_("无法连接到更新服务：%s"),
                                              err ? err->message : _("未知"));
      agentos_ota_set_status (self, msg);
      return;
    }

  self->in_action = TRUE;
  set_busy (self, TRUE);
  agentos_ota_set_status (self, _("正在请求重启…"));

  ctx = g_new0 (AsyncCallCtx, 1);
  ctx->self = self;
  ctx->method_name = g_strdup ("RequestReboot");
  ctx->expected_phase = g_strdup ("rebooting");

  g_dbus_proxy_call (proxy, "RequestReboot",
                     g_variant_new ("()"),
                     G_DBUS_CALL_FLAGS_NONE, -1, NULL,
                     on_void_method_done, ctx);
}

static void
on_agentos_ota_cancel_clicked (CcAgentosPanel *self)
{
  /* Cancel is only valid during the download phase. */
  GDBusProxy *proxy = NULL;
  g_autoptr(GError) err = NULL;
  AsyncCallCtx *ctx = NULL;

  proxy = ensure_dbus_proxy (self, &err);
  if (proxy == NULL)
    {
      g_autofree char *msg = g_strdup_printf (_("无法连接到更新服务：%s"),
                                              err ? err->message : _("未知"));
      agentos_ota_set_status (self, msg);
      return;
    }

  self->in_action = TRUE;
  set_busy (self, TRUE);
  agentos_ota_set_status (self, _("正在取消…"));

  ctx = g_new0 (AsyncCallCtx, 1);
  ctx->self = self;
  ctx->method_name = g_strdup ("Cancel");
  ctx->expected_phase = g_strdup ("idle");

  g_dbus_proxy_call (proxy, "Cancel",
                     g_variant_new ("()"),
                     G_DBUS_CALL_FLAGS_NONE, -1, NULL,
                     on_void_method_done, ctx);
}

static void
on_agentos_ota_diagnostics_clicked (CcAgentosPanel *self)
{
  /* SubTask 15.5: export diagnostics via D-Bus GetFailureReport(id).
   * The id comes from the last status query (or "latest" if unknown).
   * The daemon already scrubs secrets per the 脱敏 contract; we just display
   * the report (which includes a path/details field). NO shell spawn. */
  GDBusProxy *proxy = NULL;
  g_autoptr(GError) err = NULL;
  AsyncCallCtx *ctx = NULL;
  const char *id = NULL;

  proxy = ensure_dbus_proxy (self, &err);
  if (proxy == NULL)
    {
      g_autofree char *msg = g_strdup_printf (_("无法连接到更新服务：%s"),
                                              err ? err->message : _("未知"));
      agentos_ota_set_status (self, msg);
      return;
    }

  id = self->last_update_id ? self->last_update_id : "latest";

  self->in_action = TRUE;
  set_busy (self, TRUE);
  agentos_ota_set_status (self, _("正在导出诊断包…"));

  ctx = g_new0 (AsyncCallCtx, 1);
  ctx->self = self;
  ctx->method_name = g_strdup ("GetFailureReport");

  g_dbus_proxy_call (proxy, "GetFailureReport",
                     g_variant_new ("(s)", id),
                     G_DBUS_CALL_FLAGS_NONE, -1, NULL,
                     on_get_failure_report_done, ctx);
}

/* ── 重装系统 callbacks ──────────────────────────────────────────────── */

static void
on_prepare_reinstall_done (GObject      *source,
                           GAsyncResult *res,
                           gpointer      user_data)
{
  AsyncCallCtx *ctx = user_data;
  CcAgentosPanel *self = ctx->self;
  g_autoptr(GError) err = NULL;
  g_autoptr(GVariant) reply = NULL;
  g_autoptr(GVariant) child = NULL;
  g_autofree char *json_str = NULL;

  reply = g_dbus_proxy_call_finish (G_DBUS_PROXY (source), res, &err);
  if (reply == NULL)
    {
      g_autofree char *err_msg = err ? g_strdup (err->message) : g_strdup ("unknown");
      g_autofree char *msg = g_strdup_printf (_("准备重装失败：%s"), err_msg);
      if (self->agentos_reinstall_status_row)
        adw_action_row_set_subtitle (self->agentos_reinstall_status_row, msg);
      self->in_action = FALSE;
      set_busy (self, FALSE);
      async_call_ctx_free (ctx);
      return;
    }

  child = g_variant_get_child_value (reply, 0);
  if (child == NULL)
    {
      if (self->agentos_reinstall_status_row)
        adw_action_row_set_subtitle (self->agentos_reinstall_status_row,
                                     _("准备重装失败：空响应"));
      self->in_action = FALSE;
      set_busy (self, FALSE);
      async_call_ctx_free (ctx);
      return;
    }

  json_str = g_variant_dup_string (child, NULL);
  {
    g_autofree char *iso_path = json_extract_string (json_str, "iso_path");
    g_autofree char *data_dev = json_extract_string (json_str, "data_device");
    g_autofree char *status_msg = NULL;

    if (iso_path != NULL && data_dev != NULL)
      status_msg = g_strdup_printf (_("已就绪 · 介质 %s（%s）"), iso_path, data_dev);
    else if (iso_path != NULL)
      status_msg = g_strdup_printf (_("已就绪 · 介质 %s"), iso_path);
    else
      status_msg = g_strdup (_("已就绪"));

    if (self->agentos_reinstall_status_row)
      adw_action_row_set_subtitle (self->agentos_reinstall_status_row, status_msg);
    if (self->agentos_reinstall_iso_row)
      {
        if (iso_path != NULL)
          {
            adw_action_row_set_subtitle (self->agentos_reinstall_iso_row, iso_path);
            gtk_widget_set_visible (GTK_WIDGET (self->agentos_reinstall_iso_row), TRUE);
          }
      }
  }

  self->reinstall_prepared = TRUE;
  if (self->agentos_reinstall_reboot_button)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_reinstall_reboot_button), TRUE);

  self->in_action = FALSE;
  set_busy (self, FALSE);
  async_call_ctx_free (ctx);
}

static void
on_agentos_reinstall_prepare_clicked (CcAgentosPanel *self)
{
  /* 触发 D-Bus prepare_reinstall(iso_path, wipe_data)：
   *   - iso_path: 用户选定的本地 ISO 路径（若未选，弹 FileChooserNative）
   *   - wipe_data: 由 self->agentos_reinstall_wipe_switch 决定
   * daemon 创建快照（常规重装）或清空数据卷（全量重装）→ 写新系统 →
   * dd recovery → 写 trial 标记 + 武装 boot_fallback。不重启，等用户点「立即重启」。 */
  GDBusProxy *proxy = NULL;
  g_autoptr(GError) err = NULL;
  AsyncCallCtx *ctx = NULL;
  gboolean wipe_data = FALSE;
  const char *iso_path = NULL;

  /* 若未选 ISO，弹 FileChooserNative 让用户选 */
  if (self->reinstall_iso_path == NULL || *self->reinstall_iso_path == '\0')
    {
      GtkFileChooserNative *chooser = NULL;
      GtkFileFilter *filter = NULL;
      GtkWidget *toplevel = GTK_WIDGET (self);
      GtkRoot *root = gtk_widget_get_root (toplevel);
      gint resp;

      chooser = gtk_file_chooser_native_new (
          _("选择 AgentOS X 安装 ISO"),
          GTK_WINDOW (root),
          GTK_FILE_CHOOSER_ACTION_OPEN,
          _("打开"), _("取消"));
      filter = gtk_file_filter_new ();
      gtk_file_filter_set_name (filter, _("AgentOS ISO 镜像 (*.iso)"));
      gtk_file_filter_add_pattern (filter, "*.iso");
      gtk_file_chooser_add_filter (GTK_FILE_CHOOSER (chooser), filter);

      resp = gtk_native_dialog_run (GTK_NATIVE_DIALOG (chooser));
      if (resp == GTK_RESPONSE_ACCEPT)
        {
          g_autofree char *path = gtk_file_chooser_get_filename (GTK_FILE_CHOOSER (chooser));
          g_clear_pointer (&self->reinstall_iso_path, g_free);
          self->reinstall_iso_path = g_strdup (path);
          if (self->agentos_reinstall_iso_row)
            {
              adw_action_row_set_subtitle (self->agentos_reinstall_iso_row, path);
              gtk_widget_set_visible (GTK_WIDGET (self->agentos_reinstall_iso_row), TRUE);
            }
        }
      g_object_unref (chooser);

      if (self->reinstall_iso_path == NULL || *self->reinstall_iso_path == '\0')
        {
          /* 用户取消选择 — 不进入重装流程 */
          if (self->agentos_reinstall_status_row)
            adw_action_row_set_subtitle (self->agentos_reinstall_status_row,
                                         _("未选择 ISO，已取消"));
          return;
        }
    }

  iso_path = self->reinstall_iso_path;
  if (self->agentos_reinstall_wipe_switch)
    wipe_data = gtk_switch_get_active (self->agentos_reinstall_wipe_switch);

  proxy = ensure_dbus_proxy (self, &err);
  if (proxy == NULL)
    {
      g_autofree char *msg = g_strdup_printf (_("无法连接到更新服务：%s"),
                                              err ? err->message : _("未知"));
      if (self->agentos_reinstall_status_row)
        adw_action_row_set_subtitle (self->agentos_reinstall_status_row, msg);
      return;
    }

  self->in_action = TRUE;
  set_busy (self, TRUE);
  if (self->agentos_reinstall_status_row)
    adw_action_row_set_subtitle (self->agentos_reinstall_status_row,
                                 wipe_data
                                   ? _("正在清空数据卷 + 写新系统 + 武装 boot_fallback…")
                                   : _("正在创建快照 + 写新系统 + 武装 boot_fallback…"));

  ctx = g_new0 (AsyncCallCtx, 1);
  ctx->self = self;
  ctx->method_name = g_strdup ("prepare_reinstall");
  ctx->expected_phase = g_strdup ("reinstall_preparing");

  /* 签名: prepare_reinstall(iso_path:s, wipe_data:b) → JSON string */
  g_dbus_proxy_call (proxy, "prepare_reinstall",
                     g_variant_new ("(sb)", iso_path, wipe_data),
                     G_DBUS_CALL_FLAGS_NONE, -1, NULL,
                     on_prepare_reinstall_done, ctx);
}

static void
on_agentos_reinstall_reboot_clicked (CcAgentosPanel *self)
{
  /* 用户点「立即重启」→ 复用 OTA RequestReboot 路径（systemd 重启）。
   * GRUB 已被 prepare_reinstall 设为 next_entry=agentos-reinstall，重启即进 ISO。 */
  GDBusProxy *proxy = NULL;
  g_autoptr(GError) err = NULL;
  AsyncCallCtx *ctx = NULL;

  if (!self->reinstall_prepared)
    {
      if (self->agentos_reinstall_status_row)
        adw_action_row_set_subtitle (self->agentos_reinstall_status_row,
                                     _("请先点「准备重装」"));
      return;
    }

  proxy = ensure_dbus_proxy (self, &err);
  if (proxy == NULL)
    {
      g_autofree char *msg = g_strdup_printf (_("无法连接到更新服务：%s"),
                                              err ? err->message : _("未知"));
      if (self->agentos_reinstall_status_row)
        adw_action_row_set_subtitle (self->agentos_reinstall_status_row, msg);
      return;
    }

  self->in_action = TRUE;
  set_busy (self, TRUE);
  if (self->agentos_reinstall_status_row)
    adw_action_row_set_subtitle (self->agentos_reinstall_status_row,
                                 _("正在重启…"));

  ctx = g_new0 (AsyncCallCtx, 1);
  ctx->self = self;
  ctx->method_name = g_strdup ("RequestReboot");
  ctx->expected_phase = g_strdup ("rebooting");

  g_dbus_proxy_call (proxy, "RequestReboot",
                     g_variant_new ("()"),
                     G_DBUS_CALL_FLAGS_NONE, -1, NULL,
                     on_void_method_done, ctx);
}

/* ── 单槽位 + 快照方案新增 callbacks（设计文档 v2.1 §11.1） ─────────── */

/* 「清空所有数据」开关状态变化：勾选后显示「一键备份到 sda1」行 + 警告。
 * 不勾选时隐藏备份行。开关状态通过 self->agentos_reinstall_wipe_switch 读取，
 * 在 on_agentos_reinstall_prepare_clicked 时传入 prepare_reinstall(wipe_data)。 */
static void
on_agentos_reinstall_wipe_switched (CcAgentosPanel *self)
{
  gboolean wipe = FALSE;

  if (self->agentos_reinstall_wipe_switch)
    wipe = gtk_switch_get_active (self->agentos_reinstall_wipe_switch);

  /* 勾选时弹二次确认对话框（清空数据不可回滚） */
  if (wipe)
    {
      GtkWidget *toplevel = GTK_WIDGET (self);
      GtkWidget *dialog = gtk_message_dialog_new (
          GTK_WINDOW (gtk_widget_get_root (toplevel)),
          GTK_DIALOG_MODAL | GTK_DIALOG_DESTROY_WITH_PARENT,
          GTK_MESSAGE_WARNING,
          GTK_BUTTONS_OK_CANCEL,
          _("确认清空所有数据？"));
      gtk_message_dialog_format_secondary_text (
          GTK_MESSAGE_DIALOG (dialog),
          _("此操作将清空用户文件、数据库、密钥等数据卷内容，且不支持自动回滚。建议先点「一键备份」。"));
      gint resp = gtk_dialog_run (GTK_DIALOG (dialog));
      gtk_widget_destroy (dialog);
      if (resp != GTK_RESPONSE_OK)
        {
          /* 用户取消 — 把开关拨回 FALSE */
          if (self->agentos_reinstall_wipe_switch)
            gtk_switch_set_active (self->agentos_reinstall_wipe_switch, FALSE);
          wipe = FALSE;
        }
    }

  /* 显示/隐藏备份行 */
  if (self->agentos_reinstall_backup_row)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_reinstall_backup_row), wipe);

  /* 更新状态行提示 */
  if (self->agentos_reinstall_status_row)
    {
      if (wipe)
        adw_action_row_set_subtitle (self->agentos_reinstall_status_row,
                                     _("已选「清空所有数据」模式（全量重装，不可回滚）"));
      else
        adw_action_row_set_subtitle (self->agentos_reinstall_status_row,
                                     _("空闲"));
    }
}

/* 「一键备份到 sda1」点击：调用 D-Bus backup_to_data_disk(target_path)
 * target_path 传空字符串 → 由 daemon 用默认 sda1 路径
 * /srv/agentnet-data/reinstall-backup-YYYYMMDD-HHMMSS/（设计文档 §10.4 / §15.1） */
static void
on_agentos_reinstall_backup_clicked (CcAgentosPanel *self)
{
  GDBusProxy *proxy = NULL;
  g_autoptr(GError) err = NULL;
  AsyncCallCtx *ctx = NULL;

  proxy = ensure_dbus_proxy (self, &err);
  if (proxy == NULL)
    {
      g_autofree char *msg = g_strdup_printf (_("无法连接到更新服务：%s"),
                                              err ? err->message : _("未知"));
      if (self->agentos_reinstall_status_row)
        adw_action_row_set_subtitle (self->agentos_reinstall_status_row, msg);
      return;
    }

  self->in_action = TRUE;
  set_busy (self, TRUE);
  if (self->agentos_reinstall_status_row)
    adw_action_row_set_subtitle (self->agentos_reinstall_status_row,
                                 _("正在备份 @home/@postgres/@secrets/@agentos-state/@etc-local/@agpk 到 sda1…"));

  ctx = g_new0 (AsyncCallCtx, 1);
  ctx->self = self;
  ctx->method_name = g_strdup ("backup_to_data_disk");
  ctx->expected_phase = g_strdup ("backup_in_progress");

  /* target_path 传空字符串 → daemon 用默认路径 */
  g_dbus_proxy_call (proxy, "backup_to_data_disk",
                     g_variant_new ("(s)", ""),
                     G_DBUS_CALL_FLAGS_NONE, -1, NULL,
                     on_prepare_reinstall_done, ctx);
}

/* 「回滚到升级前版本」点击：调用 D-Bus request_rollback()
 * 主系统无法直接回滚（@rootfs 已挂载无法删除）→ daemon 写 upgrade-failed 标记 +
 * grub-reboot recovery + reboot → recovery 自动回滚（设计文档 §10.3 / §6.3） */
static void
on_agentos_rollback_clicked (CcAgentosPanel *self)
{
  GDBusProxy *proxy = NULL;
  g_autoptr(GError) err = NULL;
  AsyncCallCtx *ctx = NULL;
  GtkWidget *toplevel = GTK_WIDGET (self);
  GtkWidget *dialog = NULL;
  gint resp;

  /* 二次确认 — 此操作会立即重启进入恢复环境 */
  dialog = gtk_message_dialog_new (
      GTK_WINDOW (gtk_widget_get_root (toplevel)),
      GTK_DIALOG_MODAL | GTK_DIALOG_DESTROY_WITH_PARENT,
      GTK_MESSAGE_WARNING,
      GTK_BUTTONS_OK_CANCEL,
      _("确认回滚到升级前版本？"));
  gtk_message_dialog_format_secondary_text (
      GTK_MESSAGE_DIALOG (dialog),
      _("系统将立即重启进入恢复环境并自动回滚到升级前快照。未保存的工作将丢失。"));
  resp = gtk_dialog_run (GTK_DIALOG (dialog));
  gtk_widget_destroy (dialog);
  if (resp != GTK_RESPONSE_OK)
    return;

  proxy = ensure_dbus_proxy (self, &err);
  if (proxy == NULL)
    {
      g_autofree char *msg = g_strdup_printf (_("无法连接到更新服务：%s"),
                                              err ? err->message : _("未知"));
      if (self->agentos_reinstall_status_row)
        adw_action_row_set_subtitle (self->agentos_reinstall_status_row, msg);
      return;
    }

  self->in_action = TRUE;
  set_busy (self, TRUE);
  if (self->agentos_reinstall_status_row)
    adw_action_row_set_subtitle (self->agentos_reinstall_status_row,
                                 _("正在触发回滚（写 upgrade-failed + grub-reboot recovery）…"));

  ctx = g_new0 (AsyncCallCtx, 1);
  ctx->self = self;
  ctx->method_name = g_strdup ("request_rollback");
  ctx->expected_phase = g_strdup ("rollback_rebooting");

  g_dbus_proxy_call (proxy, "request_rollback",
                     g_variant_new ("()"),
                     G_DBUS_CALL_FLAGS_NONE, -1, NULL,
                     on_void_method_done, ctx);
}

/* ── GObject ─────────────────────────────────────────────────────────── */

static void
cc_agentos_panel_dispose (GObject *object)
{
  CcAgentosPanel *self = CC_AGENTOS_PANEL (object);

  stop_poll (self);
  g_clear_pointer (&self->last_update_id, g_free);
  g_clear_pointer (&self->reinstall_iso_path, g_free);
  g_clear_object (&self->dbus_proxy);
  gtk_widget_dispose_template (GTK_WIDGET (self), CC_TYPE_AGENTOS_PANEL);

  G_OBJECT_CLASS (cc_agentos_panel_parent_class)->dispose (object);
}

static void
cc_agentos_panel_class_init (CcAgentosPanelClass *klass)
{
  GObjectClass *object_class = G_OBJECT_CLASS (klass);
  GtkWidgetClass *widget_class = GTK_WIDGET_CLASS (klass);

  object_class->dispose = cc_agentos_panel_dispose;

  gtk_widget_class_set_template_from_resource (
      widget_class, "/org/gnome/Settings/agentos/cc-agentos-panel.ui");

  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_group);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_status_row);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_progress_row);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_progress_bar);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_current_version_row);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_target_version_row);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_release_notes_row);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_previous_version_row);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_error_row);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_diagnostics_button);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_check_button);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_apply_button);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_reboot_button);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_cancel_button);

  /* 重装系统 */
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_reinstall_group);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_reinstall_status_row);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_reinstall_iso_row);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_reinstall_prepare_button);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_reinstall_reboot_button);
  /* 单槽位 + 快照方案新增（设计文档 v2.1 §11.1） */
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_reinstall_wipe_row);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_reinstall_wipe_switch);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_reinstall_backup_row);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_reinstall_backup_button);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_reinstall_rollback_row);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_reinstall_rollback_button);

  gtk_widget_class_bind_template_callback (widget_class, on_agentos_ota_check_clicked);
  gtk_widget_class_bind_template_callback (widget_class, on_agentos_ota_apply_clicked);
  gtk_widget_class_bind_template_callback (widget_class, on_agentos_ota_reboot_clicked);
  gtk_widget_class_bind_template_callback (widget_class, on_agentos_ota_cancel_clicked);
  gtk_widget_class_bind_template_callback (widget_class, on_agentos_ota_diagnostics_clicked);
  gtk_widget_class_bind_template_callback (widget_class, on_agentos_reinstall_prepare_clicked);
  gtk_widget_class_bind_template_callback (widget_class, on_agentos_reinstall_reboot_clicked);
  gtk_widget_class_bind_template_callback (widget_class, on_agentos_reinstall_wipe_switched);
  gtk_widget_class_bind_template_callback (widget_class, on_agentos_reinstall_backup_clicked);
  gtk_widget_class_bind_template_callback (widget_class, on_agentos_rollback_clicked);
}

static void
cc_agentos_panel_init (CcAgentosPanel *self)
{
  g_resources_register (cc_agentos_get_resource ());
  gtk_widget_init_template (GTK_WIDGET (self));

  agentos_ota_set_status (self, _("空闲"));
  agentos_ota_set_progress (self, FALSE, 0.0, NULL);
  agentos_ota_style_apply_button (self, "idle", FALSE);

  /* New rows default to hidden until status populates them. */
  if (self->agentos_ota_target_version_row)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_target_version_row), FALSE);
  if (self->agentos_ota_release_notes_row)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_release_notes_row), FALSE);
  if (self->agentos_ota_previous_version_row)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_previous_version_row), FALSE);
  if (self->agentos_ota_error_row)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_error_row), FALSE);
  if (self->agentos_ota_diagnostics_button)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_diagnostics_button), FALSE);
  if (self->agentos_ota_reboot_button)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_reboot_button), FALSE);
  if (self->agentos_ota_cancel_button)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_cancel_button), FALSE);

  /* 重装系统默认状态 */
  self->reinstall_prepared = FALSE;
  if (self->agentos_reinstall_iso_row)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_reinstall_iso_row), FALSE);
  if (self->agentos_reinstall_reboot_button)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_reinstall_reboot_button), FALSE);
  /* 单槽位 + 快照方案新增默认状态（设计文档 v2.1 §11.1）
   *   - 清空所有数据：默认不勾选
   *   - 一键备份到 sda1：默认隐藏（勾选清空数据后显示）
   *   - 回滚到升级前版本：默认隐藏（poll 状态检测到 upgrade-in-progress 标记后显示） */
  if (self->agentos_reinstall_wipe_switch)
    gtk_switch_set_active (self->agentos_reinstall_wipe_switch, FALSE);
  if (self->agentos_reinstall_backup_row)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_reinstall_backup_row), FALSE);
  if (self->agentos_reinstall_rollback_row)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_reinstall_rollback_row), FALSE);

  /* Try to connect to agentos-updated on first show; refresh status once. */
  g_idle_add (poll_status_idle_once, self);
}
