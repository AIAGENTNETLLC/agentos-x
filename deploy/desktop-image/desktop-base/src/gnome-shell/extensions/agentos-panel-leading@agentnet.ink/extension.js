/* SPDX-License-Identifier: GPL-2.0-or-later
 * Desktop top-bar leading control — product Overview entry (semantic A).
 * Full-label 活动/Activities; exclusive shell surface (close date/QS first).
 */
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import St from 'gi://St';
import Clutter from 'gi://Clutter';
import Pango from 'gi://Pango';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';

function leadingLabelText() {
    const lang = GLib.getenv('LANG') || GLib.getenv('LC_MESSAGES') || '';
    if (lang.startsWith('zh'))
        return '活动';
    return 'Activities';
}

function forceFullLabel(label) {
    const ct = label.clutter_text;
    ct.ellipsize = Pango.EllipsizeMode.NONE;
    ct.line_wrap = false;
    ct.set_single_line_mode(true);
    try {
        label.clutter_text.set_ellipsize(Pango.EllipsizeMode.NONE);
    } catch (_e) {
        /* older clutter */
    }
}

/** Close center date/calendar and right quick settings — exclusive overview. */
function closeShellPopovers() {
    // Prefer panel menuManager active menu (GNOME 46 QS is not always statusArea key)
    try {
        const mm = Main.panel?.menuManager;
        if (mm?.activeMenu)
            mm.activeMenu.close(true);
        // Some shells keep a list of menus
        if (mm?._menus) {
            for (const entry of mm._menus) {
                const menu = entry?.menu ?? entry;
                try {
                    if (menu?.isOpen)
                        menu.close(true);
                } catch (_e) {
                    /* ignore */
                }
            }
        }
    } catch (_e) {
        /* ignore */
    }

    const area = Main.panel?.statusArea;
    if (!area)
        return;

    const closeMenu = (item) => {
        try {
            if (item?.menu?.isOpen)
                item.menu.close(true);
            else if (item?.menu?.close)
                item.menu.close(true);
        } catch (_e) {
            /* ignore */
        }
    };

    closeMenu(area.dateMenu);
    closeMenu(area.quickSettings);
    closeMenu(area.aggregateMenu);

    for (const key of Object.keys(area)) {
        try {
            closeMenu(area[key]);
        } catch (_e) {
            /* ignore */
        }
    }
}

const LeadingButton = GObject.registerClass(
class LeadingButton extends PanelMenu.Button {
    _init() {
        super._init(0.0, 'AgentOS Leading', true);
        this.style_class = `${this.style_class} agentos-leading-button`;

        const box = new St.BoxLayout({
            style_class: 'agentos-leading-box',
            y_align: Clutter.ActorAlign.CENTER,
            x_expand: false,
            y_expand: true,
        });
        this._label = new St.Label({
            text: leadingLabelText(),
            y_align: Clutter.ActorAlign.CENTER,
            style_class: 'agentos-leading-label',
            x_expand: false,
        });
        forceFullLabel(this._label);
        this._label.connect('notify::text', () => forceFullLabel(this._label));
        box.add_child(this._label);
        this.add_child(box);

        this.connect('button-press-event', () => {
            // Exclusive overview (L3/L5/L7/C4/C5/G4): always drop popovers first
            closeShellPopovers();
            if (Main.overview.visible) {
                Main.overview.hide();
            } else {
                // Defer show so menu close animation does not re-steal focus
                GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
                    closeShellPopovers();
                    if (!Main.overview.visible)
                        Main.overview.show();
                    return GLib.SOURCE_REMOVE;
                });
            }
            return Clutter.EVENT_STOP;
        });
    }
});

export default class Extension {
    enable() {
        this._activities = Main.panel.statusArea.activities ?? null;
        if (this._activities?.container)
            this._activities.container.hide();

        this._button = new LeadingButton();
        Main.panel.addToStatusArea('agentos-panel-leading', this._button, 0, 'left');

        // Also close popovers whenever overview starts showing (Esc path, Super key)
        this._showingId = Main.overview.connect('showing', () => {
            closeShellPopovers();
        });
    }

    disable() {
        if (this._showingId) {
            Main.overview.disconnect(this._showingId);
            this._showingId = 0;
        }
        this._button?.destroy();
        this._button = null;
        if (this._activities?.container)
            this._activities.container.show();
        this._activities = null;
    }
}
