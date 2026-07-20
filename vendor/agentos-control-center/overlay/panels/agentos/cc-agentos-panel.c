/* cc-agentos-panel.c
 *
 * AgentOS X · System Update panel (signed OTA only).
 *
 * Contract settings-panel-system-ota 0.4.8:
 *   - check  → agentos-ota-check
 *   - apply  → agentos-ota-apply + poll agentos-ota-status
 *   - UI: human_message + GtkProgressBar only (macOS-style)
 *   - NEVER dump shell logs / raw JSON / sudo paths into subtitle
 *   - NEVER pkill agentos-control-center
 *   - NEVER apt / update-manager as system upgrade
 *
 * SPDX-License-Identifier: GPL-2.0-or-later
 */

#include "config.h"

#include "cc-agentos-panel.h"
#include "cc-agentos-resources.h"

#include <gio/gio.h>
#include <glib/gi18n.h>
#include <gtk/gtk.h>
#include <stdlib.h>
#include <string.h>

struct _CcAgentosPanel
{
  CcPanel    parent_instance;

  AdwPreferencesGroup *agentos_ota_group;
  AdwActionRow        *agentos_ota_status_row;
  AdwActionRow        *agentos_ota_progress_row;
  GtkProgressBar      *agentos_ota_progress_bar;
  GtkButton           *agentos_ota_check_button;
  GtkButton           *agentos_ota_apply_button;

  guint        poll_id;
  GSubprocess *running;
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

static int
json_extract_int (const char *json,
                  const char *key,
                  int         fallback)
{
  g_autofree char *needle = NULL;
  const char *p;
  char *end = NULL;
  long v;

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
  v = strtol (p, &end, 10);
  if (end == p)
    return fallback;
  if (v < 0)
    return 0;
  if (v > 100)
    return 100;
  return (int) v;
}

static gboolean
json_extract_bool_in_progress_bar (const char *json,
                                   const char *key,
                                   gboolean    fallback)
{
  const char *pb;
  const char *p;
  g_autofree char *needle = NULL;

  if (json == NULL)
    return fallback;
  pb = strstr (json, "\"progress_bar\"");
  if (pb == NULL)
    return fallback;
  needle = g_strdup_printf ("\"%s\"", key);
  p = strstr (pb, needle);
  if (p == NULL || p - pb > 400)
    return fallback;
  p += strlen (needle);
  while (*p == ' ' || *p == '\t' || *p == '\n' || *p == ':')
    p++;
  if (g_str_has_prefix (p, "true"))
    return TRUE;
  if (g_str_has_prefix (p, "false"))
    return FALSE;
  return fallback;
}

static gboolean
message_looks_technical (const char *s)
{
  g_autofree char *low = NULL;

  if (s == NULL || *s == '\0')
    return TRUE;
  low = g_ascii_strdown (s, -1);
  if (strstr (low, "sudo") || strstr (low, "pkexec") || strstr (low, "/tmp/")
      || strstr (low, "/usr/") || strstr (low, "privileged")
      || strstr (low, "latest.json") || strstr (low, "http://")
      || strstr (low, "https://") || strstr (low, "exit ")
      || strstr (low, "\"phase\"") || strstr (low, "\"percent\"")
      || strstr (low, "curl") || strstr (low, "agentx-"))
    return TRUE;
  return FALSE;
}

/* ── UI helpers ──────────────────────────────────────────────────────── */

static void
agentos_ota_set_status (CcAgentosPanel *self,
                        const char     *subtitle)
{
  if (self->agentos_ota_status_row == NULL)
    return;
  if (message_looks_technical (subtitle))
    adw_action_row_set_subtitle (self->agentos_ota_status_row, _("正在更新…"));
  else
    adw_action_row_set_subtitle (self->agentos_ota_status_row,
                                 subtitle && *subtitle ? subtitle : _("空闲"));
}

static void
agentos_ota_set_progress (CcAgentosPanel *self,
                          gboolean        visible,
                          int             percent,
                          const char     *text)
{
  double frac;

  if (self->agentos_ota_progress_bar == NULL)
    return;

  percent = CLAMP (percent, 0, 100);
  frac = percent / 100.0;

  gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_progress_bar), visible);
  if (self->agentos_ota_progress_row)
    gtk_widget_set_visible (GTK_WIDGET (self->agentos_ota_progress_row), visible);

  if (!visible)
    {
      gtk_progress_bar_set_fraction (self->agentos_ota_progress_bar, 0);
      gtk_progress_bar_set_text (self->agentos_ota_progress_bar, "");
      return;
    }

  gtk_progress_bar_set_fraction (self->agentos_ota_progress_bar, frac);
  if (text && *text && !message_looks_technical (text))
    {
      g_autofree char *label = g_strdup_printf ("%s  %d%%", text, percent);
      gtk_progress_bar_set_show_text (self->agentos_ota_progress_bar, TRUE);
      gtk_progress_bar_set_text (self->agentos_ota_progress_bar, label);
    }
  else
    {
      g_autofree char *label = g_strdup_printf ("%d%%", percent);
      gtk_progress_bar_set_show_text (self->agentos_ota_progress_bar, TRUE);
      gtk_progress_bar_set_text (self->agentos_ota_progress_bar, label);
    }
}

static char *
find_helper (const char *name)
{
  static const char *dirs[] = {
    "/usr/local/bin",
    "/usr/bin",
    "/opt/agentx/bin",
    NULL
  };
  int i;

  for (i = 0; dirs[i]; i++)
    {
      char *p = g_build_filename (dirs[i], name, NULL);
      if (g_file_test (p, G_FILE_TEST_IS_EXECUTABLE))
        return p;
      g_free (p);
    }
  return g_find_program_in_path (name);
}

static void
set_busy (CcAgentosPanel *self,
          gboolean        busy)
{
  if (self->agentos_ota_check_button)
    gtk_widget_set_sensitive (GTK_WIDGET (self->agentos_ota_check_button), !busy);
  if (self->agentos_ota_apply_button)
    gtk_widget_set_sensitive (GTK_WIDGET (self->agentos_ota_apply_button), !busy);
}

/* Accent (suggested-action) only while an update is available or retryable.
 * After completed / idle / up-to-date → remove class so button is neutral gray. */
static void
agentos_ota_style_apply_button (CcAgentosPanel *self,
                                const char     *apply_state,
                                const char     *phase,
                                gboolean        update_available)
{
  GtkWidget *w;
  gboolean suggested = FALSE;

  if (self->agentos_ota_apply_button == NULL)
    return;
  w = GTK_WIDGET (self->agentos_ota_apply_button);

  if (apply_state != NULL)
    {
      if (g_strcmp0 (apply_state, "completed") == 0
          || g_strcmp0 (apply_state, "idle") == 0)
        suggested = FALSE;
      else if (g_strcmp0 (apply_state, "in_progress") == 0)
        suggested = FALSE;
      else if (g_strcmp0 (apply_state, "failed") == 0
               || g_strcmp0 (apply_state, "blocked") == 0)
        suggested = TRUE; /* retry */
      else
        suggested = update_available;
    }
  else
    suggested = update_available;

  if (phase != NULL
      && (g_strcmp0 (phase, "completed") == 0
          || g_strcmp0 (phase, "idle") == 0
          || g_strcmp0 (phase, "ready") == 0))
    suggested = FALSE;
  if (phase != NULL
      && (g_strcmp0 (phase, "failed") == 0 || g_strcmp0 (phase, "blocked") == 0))
    suggested = TRUE;

  if (suggested)
    gtk_widget_add_css_class (w, "suggested-action");
  else
    gtk_widget_remove_css_class (w, "suggested-action");
}

static gboolean
apply_status_json (CcAgentosPanel *self,
                   const char     *json)
{
  g_autofree char *human = NULL;
  g_autofree char *apply_state = NULL;
  g_autofree char *phase = NULL;
  int percent;
  gboolean bar_vis;
  gboolean terminal = FALSE;

  if (json == NULL || *json == '\0')
    return FALSE;

  human = json_extract_string (json, "human_message");
  if (human == NULL || message_looks_technical (human))
    {
      g_free (human);
      human = json_extract_string (json, "message");
    }
  if (human != NULL && message_looks_technical (human))
    g_clear_pointer (&human, g_free);

  apply_state = json_extract_string (json, "apply_state");
  phase = json_extract_string (json, "phase");
  percent = json_extract_int (json, "percent", 0);
  bar_vis = json_extract_bool_in_progress_bar (json, "visible", FALSE);
  /* optional: "update_available": true from agentos-ota-status */
  {
    gboolean upd = FALSE;
    const char *ua = strstr (json, "\"update_available\"");
    if (ua != NULL)
      {
        const char *p = ua + strlen ("\"update_available\"");
        while (*p == ' ' || *p == '\t' || *p == '\n' || *p == ':')
          p++;
        if (g_str_has_prefix (p, "true"))
          upd = TRUE;
      }
    agentos_ota_style_apply_button (self, apply_state, phase, upd);
  }

  if (!bar_vis && apply_state != NULL
      && g_strcmp0 (apply_state, "in_progress") == 0)
    bar_vis = TRUE;
  if (!bar_vis && phase != NULL
      && (g_strcmp0 (phase, "downloading") == 0
          || g_strcmp0 (phase, "applying") == 0
          || g_strcmp0 (phase, "elevating") == 0
          || g_strcmp0 (phase, "starting") == 0
          || g_strcmp0 (phase, "checking") == 0
          || g_strcmp0 (phase, "verifying") == 0))
    bar_vis = TRUE;

  if (human == NULL || *human == '\0')
    {
      if (phase && g_strcmp0 (phase, "elevating") == 0)
        human = g_strdup (_("请输入管理员密码以继续…"));
      else if (phase && g_strcmp0 (phase, "downloading") == 0)
        human = g_strdup (_("正在下载更新…"));
      else if (phase && g_strcmp0 (phase, "applying") == 0)
        human = g_strdup (_("正在安装更新…"));
      else if (phase && g_strcmp0 (phase, "completed") == 0)
        human = g_strdup (_("更新完成"));
      else if (phase && g_strcmp0 (phase, "failed") == 0)
        human = g_strdup (_("更新未完成"));
      else if (phase && g_strcmp0 (phase, "blocked") == 0)
        human = g_strdup (_("暂时无法更新"));
      else
        human = g_strdup (_("正在更新…"));
    }

  agentos_ota_set_status (self, human);
  agentos_ota_set_progress (self, bar_vis, percent, human);

  if (apply_state && (g_strcmp0 (apply_state, "completed") == 0
                      || g_strcmp0 (apply_state, "failed") == 0
                      || g_strcmp0 (apply_state, "blocked") == 0))
    terminal = TRUE;
  if (phase && (g_strcmp0 (phase, "completed") == 0
                || g_strcmp0 (phase, "failed") == 0
                || g_strcmp0 (phase, "blocked") == 0))
    terminal = TRUE;

  if (terminal)
    {
      if (apply_state && g_strcmp0 (apply_state, "completed") == 0)
        {
          agentos_ota_set_status (self, _("更新完成"));
          /* Hide progress shortly after success — not a permanent red CTA */
          agentos_ota_set_progress (self, FALSE, 100, _("更新完成"));
          agentos_ota_style_apply_button (self, "completed", "completed", FALSE);
        }
      else if (apply_state && g_strcmp0 (apply_state, "blocked") == 0)
        {
          agentos_ota_set_status (self, human);
          agentos_ota_set_progress (self, FALSE, 0, NULL);
          agentos_ota_style_apply_button (self, "blocked", phase, TRUE);
        }
      else
        {
          agentos_ota_set_status (self, human && !message_looks_technical (human)
                                          ? human
                                          : _("更新未完成"));
          agentos_ota_set_progress (self, FALSE, 0, NULL);
          agentos_ota_style_apply_button (self, "failed", phase, TRUE);
        }
      set_busy (self, FALSE);
    }

  return terminal;
}

static gboolean
poll_status_once (gpointer data)
{
  CcAgentosPanel *self = data;
  g_autofree char *status_bin = find_helper ("agentos-ota-status");
  g_autoptr(GError) err = NULL;
  g_autofree char *stdout_buf = NULL;
  g_autofree char *stderr_buf = NULL;
  int status = 0;

  if (status_bin == NULL)
    {
      agentos_ota_set_status (self, _("正在更新…"));
      return G_SOURCE_CONTINUE;
    }

  if (!g_spawn_command_line_sync (status_bin, &stdout_buf, &stderr_buf, &status, &err))
    {
      agentos_ota_set_status (self, _("正在更新…"));
      return G_SOURCE_CONTINUE;
    }

  if (stdout_buf && *stdout_buf)
    {
      if (apply_status_json (self, stdout_buf))
        {
          self->poll_id = 0;
          return G_SOURCE_REMOVE;
        }
      return G_SOURCE_CONTINUE;
    }

  agentos_ota_set_status (self, _("正在更新…"));
  return G_SOURCE_CONTINUE;
}

/* Idle: refresh panel once when opened (do not leave CONTINUE loop). */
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
  self->poll_id = g_timeout_add_seconds (1, poll_status_once, self);
}

static void
on_helper_done (GObject      *source,
                GAsyncResult *res,
                gpointer      user_data)
{
  CcAgentosPanel *self = user_data;
  g_autoptr(GError) err = NULL;
  g_autofree char *stdout_buf = NULL;
  g_autofree char *stderr_buf = NULL;
  gboolean ok;
  g_autofree char *status_bin = NULL;
  g_autofree char *st_out = NULL;
  g_autofree char *st_err = NULL;
  int st = 0;

  ok = g_subprocess_communicate_utf8_finish (G_SUBPROCESS (source), res,
                                             &stdout_buf, &stderr_buf, &err);

  /* Final status from agentos-ota-status — never raw helper stdout. */
  status_bin = find_helper ("agentos-ota-status");
  if (status_bin
      && g_spawn_command_line_sync (status_bin, &st_out, &st_err, &st, NULL)
      && st_out && *st_out)
    {
      apply_status_json (self, st_out);
    }
  else if (!ok)
    {
      agentos_ota_set_status (self, _("更新未完成"));
      agentos_ota_set_progress (self, FALSE, 0, NULL);
    }
  else if (g_subprocess_get_successful (G_SUBPROCESS (source)))
    {
      agentos_ota_set_status (self, _("更新完成"));
      agentos_ota_set_progress (self, FALSE, 100, _("更新完成"));
      agentos_ota_style_apply_button (self, "completed", "completed", FALSE);
    }
  else
    {
      if (stdout_buf && strstr (stdout_buf, "privilege_required"))
        agentos_ota_set_status (self, _("需要管理员权限"));
      else if (stdout_buf && strstr (stdout_buf, "human_message"))
        {
          g_autofree char *hm = json_extract_string (stdout_buf, "human_message");
          if (hm && !message_looks_technical (hm))
            agentos_ota_set_status (self, hm);
          else
            agentos_ota_set_status (self, _("更新未完成"));
        }
      else
        agentos_ota_set_status (self, _("更新未完成"));
      agentos_ota_set_progress (self, FALSE, 0, NULL);
      agentos_ota_style_apply_button (self, "failed", "failed", TRUE);
    }

  set_busy (self, FALSE);
  stop_poll (self);
  g_clear_object (&self->running);
  (void) err;
  (void) stderr_buf;
}

static void
spawn_helper (CcAgentosPanel *self,
              const char     *helper_name,
              const char     *busy_msg)
{
  g_autofree char *bin = find_helper (helper_name);
  g_autoptr(GError) err = NULL;
  g_autoptr(GSubprocessLauncher) launcher = NULL;
  GSubprocess *proc;

  if (bin == NULL)
    {
      agentos_ota_set_status (self, _("暂时无法更新"));
      return;
    }

  agentos_ota_set_status (self, busy_msg);
  if (g_strcmp0 (helper_name, "agentos-ota-apply") == 0)
    agentos_ota_set_progress (self, TRUE, 5, busy_msg);
  set_busy (self, TRUE);

  launcher = g_subprocess_launcher_new (G_SUBPROCESS_FLAGS_STDOUT_PIPE
                                        | G_SUBPROCESS_FLAGS_STDERR_PIPE);
  g_subprocess_launcher_setenv (launcher, "PATH",
                                "/usr/local/bin:/usr/bin:/bin", TRUE);
  g_subprocess_launcher_setenv (launcher, "AGENTX_HOME",
                                g_getenv ("AGENTX_HOME") ? g_getenv ("AGENTX_HOME") : "/opt/agentx",
                                TRUE);
  g_subprocess_launcher_setenv (launcher, "AGENTOS_OTA_PROGRESS",
                                "/tmp/agentos-ota-progress.json", TRUE);
  if (g_getenv ("DISPLAY"))
    g_subprocess_launcher_setenv (launcher, "DISPLAY", g_getenv ("DISPLAY"), TRUE);
  if (g_getenv ("WAYLAND_DISPLAY"))
    g_subprocess_launcher_setenv (launcher, "WAYLAND_DISPLAY", g_getenv ("WAYLAND_DISPLAY"), TRUE);
  if (g_getenv ("XAUTHORITY"))
    g_subprocess_launcher_setenv (launcher, "XAUTHORITY", g_getenv ("XAUTHORITY"), TRUE);
  if (g_getenv ("DBUS_SESSION_BUS_ADDRESS"))
    g_subprocess_launcher_setenv (launcher, "DBUS_SESSION_BUS_ADDRESS",
                                  g_getenv ("DBUS_SESSION_BUS_ADDRESS"), TRUE);
  if (g_getenv ("XDG_RUNTIME_DIR"))
    g_subprocess_launcher_setenv (launcher, "XDG_RUNTIME_DIR",
                                  g_getenv ("XDG_RUNTIME_DIR"), TRUE);

  proc = g_subprocess_launcher_spawn (launcher, &err, bin, NULL);
  if (proc == NULL)
    {
      agentos_ota_set_status (self, _("暂时无法更新"));
      agentos_ota_set_progress (self, FALSE, 0, NULL);
      set_busy (self, FALSE);
      return;
    }

  g_clear_object (&self->running);
  self->running = proc;
  start_poll (self);
  g_subprocess_communicate_utf8_async (proc, NULL, NULL, on_helper_done, self);
}

/* ── template callbacks ──────────────────────────────────────────────── */

static void
on_agentos_ota_check_clicked (CcAgentosPanel *self)
{
  spawn_helper (self, "agentos-ota-check", _("正在检查更新…"));
}

static void
on_agentos_ota_apply_clicked (CcAgentosPanel *self)
{
  spawn_helper (self, "agentos-ota-apply", _("正在准备更新…"));
}

/* ── GObject ─────────────────────────────────────────────────────────── */

static void
cc_agentos_panel_dispose (GObject *object)
{
  CcAgentosPanel *self = CC_AGENTOS_PANEL (object);

  stop_poll (self);
  g_clear_object (&self->running);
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
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_check_button);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_apply_button);

  gtk_widget_class_bind_template_callback (widget_class, on_agentos_ota_check_clicked);
  gtk_widget_class_bind_template_callback (widget_class, on_agentos_ota_apply_clicked);
}

static void
cc_agentos_panel_init (CcAgentosPanel *self)
{
  g_resources_register (cc_agentos_get_resource ());
  gtk_widget_init_template (GTK_WIDGET (self));
  agentos_ota_set_status (self, _("空闲"));
  agentos_ota_set_progress (self, FALSE, 0, NULL);
  agentos_ota_style_apply_button (self, "idle", "idle", FALSE);
  g_idle_add (poll_status_idle_once, self);
}
