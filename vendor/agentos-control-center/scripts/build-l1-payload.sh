#!/usr/bin/env bash
# Build true L1 agentos-control-center (meson) and stage OTA control-center payload.
# Run on 宇 host (or any Linux with GCC 46 deps). Does NOT install to live /opt.
#
# Usage:
#   bash scripts/build-l1-payload.sh
# Env:
#   WORK_ROOT  default /srv/agentnet-data/ws/agentos-cc-build
#   UPSTREAM   default $WORK_ROOT/gnome-control-center-46.0.1
#   OUT_PAYLOAD default $WORK_ROOT/control-center-L1-payload.tar.gz
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK_ROOT="${WORK_ROOT:-/srv/agentnet-data/ws/agentos-cc-build}"
UPSTREAM="${UPSTREAM:-$WORK_ROOT/gnome-control-center-46.0.1}"
SRC="$WORK_ROOT/agentos-control-center-src"
BUILD="$WORK_ROOT/build-l1"
STAGE="$WORK_ROOT/stage-l1"
OUT_PAYLOAD="${OUT_PAYLOAD:-$WORK_ROOT/control-center-L1-payload.tar.gz}"
PREFIX="/opt/agentos-control-center"
TIP="$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || echo unknown)"
SHORT="$(git -C "$ROOT" rev-parse --short HEAD 2>/dev/null || echo unknown)"

if [ ! -f "$UPSTREAM/meson.build" ]; then
  echo "ERR: upstream missing at $UPSTREAM — run fetch-upstream-46.0.1.sh first" >&2
  exit 1
fi

echo "==> clean source tree from upstream"
rm -rf "$SRC" "$BUILD" "$STAGE"
mkdir -p "$WORK_ROOT"
rsync -a --delete \
  --exclude build --exclude .git \
  "$UPSTREAM/" "$SRC/"

echo "==> apply AgentOS overlay"
bash "$ROOT/scripts/apply-agentos-overlay.sh" "$SRC"

# Fix desktop categories (must be X-GNOME-PersonalizationSettings for top-level sidebar)
DESK="$SRC/panels/agentos/gnome-agentos-panel.desktop"
if [ -f "$DESK" ]; then
  sed -i \
    -e 's/^Categories=.*/Categories=GNOME;GTK;Settings;DesktopSettings;X-GNOME-Settings-Panel;X-GNOME-PersonalizationSettings;/' \
    -e 's|^Exec=.*|Exec=agentos-control-center agentos|' \
    "$DESK"
fi
# meson expects .desktop.in for i18n merge in other panels; agentos install_data uses plain desktop — OK

echo "==> register agentos in panels/meson.build"
if ! grep -q "'agentos'" "$SRC/panels/meson.build"; then
  # insert after multitasking in panels array
  python3 - <<'PY' "$SRC/panels/meson.build"
import sys
from pathlib import Path
p = Path(sys.argv[1])
t = p.read_text()
if "'agentos'" in t:
    raise SystemExit(0)
old = "  'multitasking',\n"
new = "  'multitasking',\n  'agentos',\n"
if old not in t:
    raise SystemExit("cannot find multitasking entry in panels/meson.build")
p.write_text(t.replace(old, new, 1))
print("panels/meson.build: agentos added")
PY
fi

echo "==> register agentos in shell/cc-panel-loader.c"
python3 - <<'PY' "$SRC/shell/cc-panel-loader.c"
import sys
from pathlib import Path
p = Path(sys.argv[1])
t = p.read_text()
if "cc_agentos_panel_get_type" in t:
    print("loader already has agentos")
    raise SystemExit(0)
# extern declaration
needle = "extern GType cc_applications_panel_get_type (void);"
insert = "extern GType cc_agentos_panel_get_type (void);\n" + needle
if needle not in t:
    raise SystemExit("extern block not found")
t = t.replace(needle, insert, 1)
# PANEL_TYPE entry at start of default_panels
needle2 = '  PANEL_TYPE("applications",     cc_applications_panel_get_type,         NULL),'
insert2 = '  PANEL_TYPE("agentos",          cc_agentos_panel_get_type,              NULL),\n' + needle2
if needle2 not in t:
    raise SystemExit("PANEL_TYPE applications not found")
t = t.replace(needle2, insert2, 1)
p.write_text(t)
print("cc-panel-loader.c: agentos registered")
PY

echo "==> rename shell binary → agentos-control-center"
python3 - <<'PY' "$SRC/shell/meson.build"
import sys
from pathlib import Path
p = Path(sys.argv[1])
t = p.read_text()
# executable( meson.project_name(), … ) → agentos-control-center
t2 = t.replace(
    "executable(\n  meson.project_name(),",
    "executable(\n  'agentos-control-center',",
    1,
)
if t2 == t:
    # alternate formatting
    t2 = t.replace("executable(\n  meson.project_name()", "executable(\n  'agentos-control-center'", 1)
if t2 == t:
    raise SystemExit("failed to rename executable in shell/meson.build")
p.write_text(t2)
print("shell/meson.build: binary name agentos-control-center")
PY

echo "==> panel_order: put agentos near top (sidebar 系统更新 visible)"
python3 - <<'PY' "$SRC/shell/cc-panel-list.c"
import sys
from pathlib import Path
p = Path(sys.argv[1])
t = p.read_text()
if '"agentos"' in t and "panel_order" in t:
    # already patched?
    if '  "agentos",\n' in t.split("panel_order")[1][:800]:
        print("panel_order already has agentos")
        raise SystemExit(0)
needle = '''static const gchar * const panel_order[] = {
  /* Main page */
  "wifi",
  "network",
  "wwan",
  "mobile-broadband",
  "bluetooth",

  "separator",
'''
insert = '''static const gchar * const panel_order[] = {
  /* Main page */
  "wifi",
  "network",
  "wwan",
  "mobile-broadband",
  "bluetooth",

  "agentos",  /* AgentOS System Update — top-level, never fold into system hub */

  "separator",
'''
if needle not in t:
    raise SystemExit("panel_order block not found")
p.write_text(t.replace(needle, insert, 1))
print("cc-panel-list.c: agentos in panel_order")
PY

# DO NOT rewrite cc-system-panel.c — the shell-helper OTA embed caused button
# failures (widgets missing from .ui template → NULL → silent no-response).
# OTA UI lives in the separate cc-agentos-panel.c (D-Bus, no shell spawn).
# The system panel stays as the original GNOME 46 system panel.
echo "==> keep panels/system/cc-system-panel.c as upstream (OTA = cc-agentos-panel only)"
if false; then : <<'CSC_DISABLED'

#include <config.h>

#include <glib/gi18n-lib.h>
#include <gio/gio.h>

#include "cc-list-row.h"
#include "cc-system-panel.h"
#include "cc-system-resources.h"

#include "about/cc-about-page.h"
#include "datetime/cc-datetime-page.h"
#include "region/cc-region-page.h"
#include "remote-desktop/cc-remote-desktop-page.h"
#include "remote-login/cc-remote-login-page.h"
#include "users/cc-users-page.h"

struct _CcSystemPanel
{
  CcPanel    parent_instance;

  AdwNavigationView *navigation;

  AdwActionRow *about_row;
  AdwActionRow *datetime_row;
  AdwActionRow *region_row;
  AdwActionRow *remote_desktop_row;
  AdwActionRow *users_row;

  GtkWidget *remote_login_dialog;

  AdwPreferencesGroup *agentos_ota_group;
  AdwActionRow        *agentos_ota_status_row;
  GtkButton           *agentos_ota_check_button;
  GtkButton           *agentos_ota_apply_button;

  guint        poll_id;
  GSubprocess *running;
};

CC_PANEL_REGISTER (CcSystemPanel, cc_system_panel)

static void
agentos_ota_set_status (CcSystemPanel *self,
                        const char    *subtitle)
{
  if (self->agentos_ota_status_row == NULL)
    return;
  adw_action_row_set_subtitle (self->agentos_ota_status_row, subtitle);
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
  for (int i = 0; dirs[i]; i++)
    {
      char *p = g_build_filename (dirs[i], name, NULL);
      if (g_file_test (p, G_FILE_TEST_IS_EXECUTABLE))
        return p;
      g_free (p);
    }
  return g_find_program_in_path (name);
}

static void
set_busy (CcSystemPanel *self,
          gboolean       busy)
{
  if (self->agentos_ota_check_button)
    gtk_widget_set_sensitive (GTK_WIDGET (self->agentos_ota_check_button), !busy);
  if (self->agentos_ota_apply_button)
    gtk_widget_set_sensitive (GTK_WIDGET (self->agentos_ota_apply_button), !busy);
}

static void
stop_poll (CcSystemPanel *self)
{
  if (self->poll_id != 0)
    {
      g_source_remove (self->poll_id);
      self->poll_id = 0;
    }
}

static gboolean
poll_status_once (gpointer data)
{
  CcSystemPanel *self = data;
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
    }
  return G_SOURCE_CONTINUE;
}

static void
start_poll (CcSystemPanel *self)
{
  stop_poll (self);
  self->poll_id = g_timeout_add_seconds (1, poll_status_once, self);
}

static void
on_helper_done (GObject      *source,
                GAsyncResult *res,
                gpointer      user_data)
{
  CcSystemPanel *self = user_data;
  g_autoptr(GError) err = NULL;
  g_autofree char *stdout_buf = NULL;
  g_autofree char *stderr_buf = NULL;
  gboolean ok;

  ok = g_subprocess_communicate_utf8_finish (G_SUBPROCESS (source), res,
                                             &stdout_buf, &stderr_buf, &err);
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
spawn_helper (CcSystemPanel *self,
              const char    *helper_name,
              const char    *busy_msg)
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

static void
on_agentos_ota_check_clicked (CcSystemPanel *self)
{
  spawn_helper (self, "agentos-ota-check", _("Checking for updates…"));
}

static void
on_agentos_ota_apply_clicked (CcSystemPanel *self)
{
  /* NEVER pkill control-center — keep window open and poll progress. */
  spawn_helper (self, "agentos-ota-apply", _("Applying update… keep this window open"));
}

static void
on_secure_shell_row_clicked (CcSystemPanel *self)
{
  if (self->remote_login_dialog == NULL) {
    GtkWidget *parent = cc_shell_get_toplevel (cc_panel_get_shell (CC_PANEL (self)));

    self->remote_login_dialog = g_object_new (CC_TYPE_REMOTE_LOGIN_PAGE, NULL);

    gtk_window_set_transient_for (GTK_WINDOW (self->remote_login_dialog),
                                  GTK_WINDOW (parent));
  }

  gtk_window_present (GTK_WINDOW (self->remote_login_dialog));
}

static void
on_subpage_set (CcSystemPanel *self)
{
  AdwNavigationPage *subpage;
  g_autofree gchar *tag = NULL;
  GType page_type = G_TYPE_INVALID;

  g_object_get (self, "subpage", &tag, NULL);
  if (!tag)
    return;

  if (g_str_equal (tag, "about"))
    page_type = CC_TYPE_ABOUT_PAGE;
  else if (g_str_equal (tag, "datetime"))
    page_type = CC_TYPE_DATE_TIME_PAGE;
  else if (g_str_equal (tag, "region"))
    page_type = CC_TYPE_REGION_PAGE;
  else if (g_str_equal (tag, "remote-desktop"))
    page_type = CC_TYPE_REMOTE_DESKTOP_PAGE;
  else if (g_str_equal (tag, "users"))
    page_type = CC_TYPE_USERS_PAGE;

  if (page_type == G_TYPE_INVALID)
    return;

  subpage = ADW_NAVIGATION_PAGE (g_object_new (page_type, NULL));
  if (subpage)
    adw_navigation_view_push (self->navigation, subpage);
}

static void
on_page_activated (AdwActionRow *row,
                   gpointer      user_data)
{
  CcSystemPanel *self = CC_SYSTEM_PANEL (user_data);
  GType page_type = G_TYPE_INVALID;

  if (row == self->about_row)
    page_type = CC_TYPE_ABOUT_PAGE;
  else if (row == self->datetime_row)
    page_type = CC_TYPE_DATE_TIME_PAGE;
  else if (row == self->region_row)
    page_type = CC_TYPE_REGION_PAGE;
  else if (row == self->remote_desktop_row)
    page_type = CC_TYPE_REMOTE_DESKTOP_PAGE;
  else if (row == self->users_row)
    page_type = CC_TYPE_USERS_PAGE;

  if (!page_type)
    return;

  adw_navigation_view_push (self->navigation, g_object_new (page_type, NULL));
}

static void
cc_system_panel_dispose (GObject *object)
{
  CcSystemPanel *self = CC_SYSTEM_PANEL (object);
  stop_poll (self);
  g_clear_object (&self->running);
  G_OBJECT_CLASS (cc_system_panel_parent_class)->dispose (object);
}

static void
cc_system_panel_class_init (CcSystemPanelClass *klass)
{
  GObjectClass *object_class = G_OBJECT_CLASS (klass);
  GtkWidgetClass *widget_class = GTK_WIDGET_CLASS (klass);

  object_class->dispose = cc_system_panel_dispose;

  gtk_widget_class_set_template_from_resource (widget_class, "/org/gnome/control-center/system/cc-system-panel.ui");

  gtk_widget_class_bind_template_child (widget_class, CcSystemPanel, about_row);
  gtk_widget_class_bind_template_child (widget_class, CcSystemPanel, datetime_row);
  gtk_widget_class_bind_template_child (widget_class, CcSystemPanel, region_row);
  gtk_widget_class_bind_template_child (widget_class, CcSystemPanel, remote_desktop_row);
  gtk_widget_class_bind_template_child (widget_class, CcSystemPanel, users_row);
  gtk_widget_class_bind_template_child (widget_class, CcSystemPanel, navigation);
  gtk_widget_class_bind_template_child (widget_class, CcSystemPanel, agentos_ota_group);
  gtk_widget_class_bind_template_child (widget_class, CcSystemPanel, agentos_ota_status_row);
  gtk_widget_class_bind_template_child (widget_class, CcSystemPanel, agentos_ota_check_button);
  gtk_widget_class_bind_template_child (widget_class, CcSystemPanel, agentos_ota_apply_button);

  gtk_widget_class_bind_template_callback (widget_class, on_agentos_ota_check_clicked);
  gtk_widget_class_bind_template_callback (widget_class, on_agentos_ota_apply_clicked);
  gtk_widget_class_bind_template_callback (widget_class, on_secure_shell_row_clicked);
  gtk_widget_class_bind_template_callback (widget_class, on_page_activated);

  g_type_ensure (CC_TYPE_ABOUT_PAGE);
  g_type_ensure (CC_TYPE_DATE_TIME_PAGE);
  g_type_ensure (CC_TYPE_REGION_PAGE);
  g_type_ensure (CC_TYPE_REMOTE_DESKTOP_PAGE);
  g_type_ensure (CC_TYPE_REMOTE_LOGIN_PAGE);
  g_type_ensure (CC_TYPE_USERS_PAGE);
}

static void
cc_system_panel_init (CcSystemPanel *self)
{
  g_resources_register (cc_system_get_resource ());
  gtk_widget_init_template (GTK_WIDGET (self));
  agentos_ota_set_status (self, _("Idle — press Check to query the signed index"));
  g_signal_connect_object (self, "notify::subpage", G_CALLBACK (on_subpage_set), self, G_CONNECT_SWAPPED);
}
CSC_DISABLED
fi

# Ensure agentos meson also appends panels_list like others (harmless if unused)
if ! grep -q 'panels_list' "$SRC/panels/agentos/meson.build"; then
  sed -i "1a panels_list += cappletname" "$SRC/panels/agentos/meson.build" || true
fi

echo "==> meson setup (prefix=$PREFIX)"
mkdir -p "$BUILD"
cd "$BUILD"
# privileged_group=sudo on Ubuntu; disable snap/tests for simpler deps
meson setup "$SRC" \
  --prefix="$PREFIX" \
  -Dprivileged_group=sudo \
  -Dsnap=false \
  -Dtests=false \
  -Dmalcontent=false \
  -Ddocumentation=false \
  2>&1 | tail -40

echo "==> ninja"
ninja -C "$BUILD" 2>&1 | tail -50

echo "==> DESTDIR install (NOT live /opt)"
rm -rf "$STAGE"
mkdir -p "$STAGE"
DESTDIR="$STAGE" ninja -C "$BUILD" install 2>&1 | tail -30

BIN="$STAGE$PREFIX/bin/agentos-control-center"
if [ ! -x "$BIN" ]; then
  # fallback if binary landed as gnome-control-center
  if [ -x "$STAGE$PREFIX/bin/gnome-control-center" ]; then
    mkdir -p "$(dirname "$BIN")"
    mv "$STAGE$PREFIX/bin/gnome-control-center" "$BIN"
  else
    echo "ERR: binary missing after install" >&2
    find "$STAGE$PREFIX" -type f -name '*control-center*' | head
    exit 1
  fi
fi

SHA=$(sha256sum "$BIN" | awk '{print $1}')
echo "B7 binary sha256=$SHA"

# stage payload layout control-center/{opt,META,usr}
PAY="$WORK_ROOT/payload-layout"
rm -rf "$PAY"
mkdir -p "$PAY/control-center/opt" "$PAY/control-center/usr/local/bin"
rsync -a "$STAGE$PREFIX/" "$PAY/control-center/opt/agentos-control-center/"
# wrappers
cat >"$PAY/control-center/usr/local/bin/agentos-control-center" <<'W'
#!/bin/bash
export XDG_DATA_DIRS="/opt/agentos-control-center/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec /opt/agentos-control-center/bin/agentos-control-center "$@"
W
cat >"$PAY/control-center/usr/local/bin/agentos-settings" <<'W'
#!/bin/bash
export XDG_DATA_DIRS="/opt/agentos-control-center/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec /opt/agentos-control-center/bin/agentos-control-center "$@"
W
chmod 755 "$PAY/control-center/usr/local/bin/"*

python3 - <<PY
import json, pathlib
meta = {
  "product": "agentos-control-center",
  "sha256": "$SHA",
  "install_prefix": "$PREFIX",
  "binary": "$PREFIX/bin/agentos-control-center",
  "u4_claim": "L1_meson_rebuild",
  "b7s": {
    "repo": "agentos-x",
    "path": "vendor/agentos-control-center",
    "tip": "$TIP",
    "tip_short": "$SHORT",
    "upstream": "gnome-control-center-46.0.1",
    "status": "full-meson-elf-rebuild"
  },
  "notes": "L1 meson rebuild: vendor overlay + independent agentos panel (D-Bus). System panel kept upstream (no shell-helper embed). No web console."
}
pathlib.Path("$PAY/control-center/META.json").write_text(json.dumps(meta, indent=2, ensure_ascii=False) + "\n")
print(meta)
PY

tar -C "$PAY" -czf "$OUT_PAYLOAD" control-center
echo "OUT_PAYLOAD=$OUT_PAYLOAD"
sha256sum "$OUT_PAYLOAD"
echo "B7=$SHA"
echo "BUILD_L1_OK"
