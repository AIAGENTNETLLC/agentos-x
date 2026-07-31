/* SPDX-License-Identifier: GPL-2.0-or-later
 * Desktop top-bar leading control — product-readable full label, not pinprick dots.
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
    // Default panel buttons ellipsize to "活…" — ban that path.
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

const LeadingButton = GObject.registerClass(
class LeadingButton extends PanelMenu.Button {
    _init() {
        // dontCreateMenu=true — overview toggle, not a dropdown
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
        // Re-assert after text mutations / theme reloads
        this._label.connect('notify::text', () => forceFullLabel(this._label));
        box.add_child(this._label);
        this.add_child(box);

        this.connect('button-press-event', () => {
            Main.overview.toggle();
            return Clutter.EVENT_STOP;
        });
    }
});

export default class Extension {
    enable() {
        // Hide stock Activities (Ubuntu draws near-invisible workspace dots)
        this._activities = Main.panel.statusArea.activities ?? null;
        if (this._activities?.container)
            this._activities.container.hide();

        this._button = new LeadingButton();
        Main.panel.addToStatusArea('agentos-panel-leading', this._button, 0, 'left');
    }

    disable() {
        this._button?.destroy();
        this._button = null;
        if (this._activities?.container)
            this._activities.container.show();
        this._activities = null;
    }
}
