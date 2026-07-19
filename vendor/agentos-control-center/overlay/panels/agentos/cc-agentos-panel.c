/* cc-agentos-panel.c
 *
 * AgentOS X · System Update panel (signed OTA only).
 *
 * Contract (AgentOS-Sources settings-panel-system-ota):
 *   - check  → agentos-ota-check  (or bin/ota-check.sh)
 *   - apply  → agentos-ota-apply  (or bin/ota-apply.sh)  + poll agentos-ota-status
 *   - NEVER pkill agentos-control-center / gnome-control-center
 *   - NEVER apt / update-manager as system upgrade
 *
 * Rebuild: see vendor/agentos-control-center/README.md
 * SPDX-License-Identifier: GPL-2.0-or-later
 */

#include "config.h"

#include "cc-agentos-panel.h"
#include "cc-agentos-resources.h"

#include <gio/gio.h>
#include <glib/gi18n.h>
#include <gtk/gtk.h>

struct _CcAgentosPanel
{
  CcPanel    parent_instance;

  AdwPreferencesGroup *agentos_ota_group;
  AdwActionRow        *agentos_ota_status_row;
  GtkButton           *agentos_ota_check_button;
  GtkButton           *agentos_ota_apply_button;
  GtkButton           *talk_button;

  guint      poll_id;
  GSubprocess *running;
};

CC_PANEL_REGISTER (CcAgentosPanel, cc_agentos_panel)

/* ── helpers ─────────────────────────────────────────────────────────── */

static void
agentos_ota_set_status (CcAgentosPanel *self,
                        const char     *subtitle)
{
  if (self->agentos_ota_status_row == NULL)
    return;
  adw_action_row_set_subtitle (self->agentos_ota_status_row, subtitle);
}

static char *
find_helper (const char *name)
{
  /* Prefer installed wrappers from settings-panel-system-ota install. */
  static const char *dirs[] = {
    "/usr/local/bin",
    "/usr/bin",
    "/opt/agentx/bin",
    NULL
  };
  for (int i = 0; dirs[i]; i++)
    {
      char *p = g_build_filename (dirs[i], name, NULL);
      if (g_file_test (p, G_FILE_TEST_IS_EXECUTABLE))
        return p;
      g_free (p);
    }
  /* PATH fallback */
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
      agentos_ota_set_status (self, _("Applying… (no agentos-ota-status helper)"));
      return G_SOURCE_CONTINUE;
    }

  if (!g_spawn_command_line_sync (status_bin, &stdout_buf, &stderr_buf, &status, &err))
    {
      agentos_ota_set_status (self, err ? err->message : _("status failed"));
      return G_SOURCE_CONTINUE;
    }

  /* Prefer progress file if present (JSON phase/percent). */
  {
    g_autofree char *prog = NULL;
    gsize len = 0;
    if (g_file_get_contents ("/tmp/agentos-ota-progress.json", &prog, &len, NULL) && len > 0)
      {
        agentos_ota_set_status (self, prog);
        if (strstr (prog, "\"phase\":\"completed\"") != NULL
            || strstr (prog, "\"ok\":true") != NULL)
          {
            agentos_ota_set_status (self, _("Update completed"));
            set_busy (self, FALSE);
            self->poll_id = 0;
            return G_SOURCE_REMOVE;
          }
        if (strstr (prog, "\"phase\":\"failed\"") != NULL
            || strstr (prog, "\"ok\":false") != NULL)
          {
            agentos_ota_set_status (self, prog);
            set_busy (self, FALSE);
            self->poll_id = 0;
            return G_SOURCE_REMOVE;
          }
        return G_SOURCE_CONTINUE;
      }
  }

  if (stdout_buf && *stdout_buf)
    agentos_ota_set_status (self, g_strstrip (stdout_buf));

  return G_SOURCE_CONTINUE;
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

  ok = g_subprocess_communicate_utf8_finish (G_SUBPROCESS (source), res,
                                             &stdout_buf, &stderr_buf, &err);

  /* Keep panel open — never pkill ourselves. */
  if (!ok)
    {
      agentos_ota_set_status (self, err ? err->message : _("Helper failed"));
      set_busy (self, FALSE);
      stop_poll (self);
      return;
    }

  if (g_subprocess_get_successful (G_SUBPROCESS (source)))
    {
      if (stdout_buf && *stdout_buf)
        agentos_ota_set_status (self, g_strstrip (stdout_buf));
      else
        agentos_ota_set_status (self, _("Done"));
    }
  else
    {
      const char *msg = (stderr_buf && *stderr_buf) ? stderr_buf :
                        (stdout_buf && *stdout_buf) ? stdout_buf :
                        _("Command failed");
      agentos_ota_set_status (self, g_strstrip ((char *) msg));
    }

  set_busy (self, FALSE);
  stop_poll (self);
  g_clear_object (&self->running);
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
      g_autofree char *msg = g_strdup_printf (
          _("Missing helper: %s (install settings-panel-system-ota)"), helper_name);
      agentos_ota_set_status (self, msg);
      return;
    }

  agentos_ota_set_status (self, busy_msg);
  set_busy (self, TRUE);

  launcher = g_subprocess_launcher_new (G_SUBPROCESS_FLAGS_STDOUT_PIPE
                                        | G_SUBPROCESS_FLAGS_STDERR_PIPE);
  /* Preserve session env so pkexec/notify work when helper elevates. */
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
      agentos_ota_set_status (self, err ? err->message : _("spawn failed"));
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
  spawn_helper (self, "agentos-ota-check", _("Checking for updates…"));
}

static void
on_agentos_ota_apply_clicked (CcAgentosPanel *self)
{
  /* Contract: keep panel open; poll progress; no pkill. */
  spawn_helper (self, "agentos-ota-apply", _("Applying update… keep this window open"));
}

static void
on_talk_clicked (CcAgentosPanel *self)
{
  g_autoptr(GError) err = NULL;
  /* Prefer desktop launcher; fallback URL */
  if (!g_spawn_command_line_async ("agentos-agentx", &err))
    {
      g_clear_error (&err);
      g_spawn_command_line_async ("xdg-open http://127.0.0.1:18086/talk/", &err);
    }
  (void) self;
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
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_check_button);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, agentos_ota_apply_button);
  gtk_widget_class_bind_template_child (widget_class, CcAgentosPanel, talk_button);

  gtk_widget_class_bind_template_callback (widget_class, on_agentos_ota_check_clicked);
  gtk_widget_class_bind_template_callback (widget_class, on_agentos_ota_apply_clicked);
  gtk_widget_class_bind_template_callback (widget_class, on_talk_clicked);
}

static void
cc_agentos_panel_init (CcAgentosPanel *self)
{
  g_resources_register (cc_agentos_get_resource ());
  gtk_widget_init_template (GTK_WIDGET (self));
  agentos_ota_set_status (self, _("Idle — press Check to query the signed index"));
}
