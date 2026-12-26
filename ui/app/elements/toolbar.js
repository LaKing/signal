// <signal-app-toolbar>, the project’s line and the status.

import { getDefaultConnection } from '../../signal-ui.js';
import { menuAction, pageHandlesShortcuts } from '../lib/menu.js';
import { setViewScroller } from '../../controls/keyboard.js';
import { onKeys } from '../../lib/keys.js';
import { controls, INITIAL, powerRequest, reduce, restartRequest } from '../lib/power.js';
import { fieldValue, openRetry, projectLabel, PROMPT, windowTitle } from '../lib/document.js';
import { archiveSave, saveReport, saveRequests } from '../lib/save.js';
import { compactStatus, statusFields } from '../lib/status.js';
import { mutedNotice, warningsNotice } from '../lib/messages.js';
import { INITIAL_TAB, select, tabForAction, TABS } from '../lib/tabs.js';
import { AppElement, el, failed } from './element.js';

/**
 * The toolbar: the power switch, the tabs (Signal Project | Parameters | Setup), the
 * project's name (with "Edited" while a .signal project's working folder
 * differs from its file), and the compact status with the last notice. No
 * Play or Stop (ADR 0033): the project runs while the power is on, and its
 * transport is its own. It switches the tabs, and runs the menu's actions:
 * the native menu's (`signal-menu`) and, without one (a browser), the app
 * commands' chords (`signal-command`, ui/controls/keyboard.js). A problem
 * with the person's keyboard shortcuts file shows as its notice.
 */
export class SignalAppToolbar extends AppElement {
  connectedCallback() {
    if (!this.firstChild) {
      this.power = INITIAL;
      this.playing = false;
      this.status = null;
      this.switch = el('button', { type: 'button', className: 'power', role: 'switch', title: 'Power: off stops everything, on restores it' });
      this.switch.addEventListener('click', () => this.toggle());
      this.tabs = new Map(
        TABS.map((t) => {
          const button = el('button', { type: 'button', role: 'tab', textContent: t.label });
          button.addEventListener('click', () => this.select(t.id));
          return [t.id, button];
        }),
      );
      this.line = el('span', { className: 'line' });
      this.note = el('span', { className: 'note' });
      this.project = null;
      this.name = el('span', { className: 'name' });
      // Its space is kept, edited or not ("Stable layout").
      this.edited = el('span', { className: 'edited', textContent: 'Edited' });
      this.append(
        this.switch,
        el('div', { className: 'tabs', role: 'tablist' }, ...this.tabs.values()),
        el('span', { className: 'project-name' }, this.name, this.edited),
        el('output', { className: 'compact-status' }, this.line, this.note),
        // The Deck's level bar (breadcrumb and zoom), docked here by the plane (`dockBar`).
        (this.planeBar = el('div', { className: 'plane-bar' })),
      );
      this.menu = (event) => this.run(event.detail);
      this.noticed = (event) => this.notice(event.detail, false);
      this.errored = (event) => this.notice(event.detail, true);
      window.addEventListener('signal-menu', this.menu);
      window.addEventListener('signal-app-notice', this.noticed);
      window.addEventListener('signal-app-error', this.errored);
      // An app command's chord in a browser (ui/controls/keyboard.js): run here, if the page can.
      this.command = (event) => {
        const action = menuAction(event.detail);
        if (!action || !pageHandlesShortcuts(globalThis)) return;
        event.preventDefault();
        if (!event.repeat) this.run(action);
      };
      window.addEventListener('signal-command', this.command);
      this.unkeys = onKeys((map, info) => {
        if (info.problems.length) this.notice(`Keyboard shortcuts: ${info.problems.length === 1 ? 'a problem' : `${info.problems.length} problems`} in ${info.path ?? 'keys.toml'}${info.fallback ? ' (the built-in keys are used)' : ''}; see Settings`, true);
      });
      // The view the page's keys scroll (Page Down, …): the shown tab when it scrolls (the plane scrolls its Stack itself).
      setViewScroller(() => {
        const tab = document.querySelector('[role="tabpanel"][data-tab]:not([hidden])');
        return tab?.classList.contains('tab-scroll') ? tab : null;
      });
      this.select(INITIAL_TAB);
      this.render();
    }
    super.connectedCallback();
  }

  disconnectedCallback() {
    window.removeEventListener('signal-menu', this.menu);
    window.removeEventListener('signal-app-notice', this.noticed);
    window.removeEventListener('signal-app-error', this.errored);
    window.removeEventListener('signal-command', this.command);
    this.unkeys?.();
    super.disconnectedCallback();
  }

  attach(connection) {
    super.attach(connection);
    this.stops.push(connection.on('app', (app) => this.app(app)));
    this.stops.push(connection.on('status', (status) => typeof status === 'object' && this.showStatus(status)));
  }

  opened() {
    this.request({ type: 'app.get' }).then((app) => this.app(app), failed);
  }

  /** Shows tab `id`: the others are hidden, never unloaded. */
  select(id) {
    this.tab = select(this.tab, id);
    for (const [tab, button] of this.tabs) button.setAttribute('aria-selected', String(tab === this.tab));
    for (const panel of document.querySelectorAll('[role="tabpanel"][data-tab]')) panel.hidden = panel.dataset.tab !== this.tab;
    if (this.planeBar) this.planeBar.hidden = this.tab !== 'plane';
  }

  /** A menu action: Open…, Save, Interface Setup…, Restart from Files; in a browser also Settings… and Keyboard Shortcuts. */
  run(action) {
    if (action === 'settings' || action === 'keys') {
      // The Settings page (ui/app/settings.html), in its own window.
      const view = action === 'keys' ? '?view=reference' : '';
      window.open(`settings.html${view}${location.hash}`, 'signal-settings');
      return;
    }
    if (action === 'save') {
      this.save();
      return;
    }
    if (action === 'restart') {
      // The project again from frame 0, from its files (ADR 0033).
      this.request(restartRequest()).catch(failed);
      return;
    }
    const target = tabForAction(action);
    if (!target) return;
    this.select(target.tab);
    if (target.focus === 'project') {
      // Without the app's folder chooser (in a browser, ⌘O): the Setup
      // tab's folder field (ADR 0023).
      const field = document.querySelector('signal-app-project input[name="project"]');
      field?.focus();
      field?.select();
    }
  }

  /** Writes every unsaved parameter again (the existing retry), then a .signal project to its file, and says how it went. */
  async save() {
    const unsaved = (this.connection ?? getDefaultConnection())?.unsaved ?? null;
    const results = await Promise.all(
      saveRequests(unsaved).map((message) =>
        this.request(message).then(
          () => ({ address: message.address }),
          (error) => ({ address: message.address, error: { code: error.code, message: error.message } }),
        ),
      ),
    );
    const report = saveReport(unsaved, results);
    const archive = report.saved ? archiveSave(this.project) : null;
    if (archive) {
      try {
        await this.request(archive);
      } catch (error) {
        failed(error);
        return;
      }
    }
    window.dispatchEvent(new CustomEvent(report.saved ? 'signal-app-notice' : 'signal-app-error', { detail: report.text }));
  }

  toggle() {
    if (this.power.pending) return;
    const message = powerRequest(this.power);
    this.power = reduce(this.power, { type: 'toggle' });
    this.render();
    this.request(message).then(
      (reply) => {
        this.power = reduce(this.power, { type: 'reply', reply });
        this.playing = reply.playing;
        this.render();
      },
      (error) => {
        this.power = reduce(this.power, { type: 'error' });
        this.render();
        failed(error);
      },
    );
  }

  app(app) {
    this.power = reduce(this.power, { type: 'app', app });
    this.playing = app.playing;
    this.project = app.project ?? null;
    // A newly muted instance: said here too, so it is seen from every tab.
    const muted = mutedNotice(this.muted ?? null, app.muted ?? null);
    const unmuted = this.muted && !app.muted;
    this.muted = app.muted ?? null;
    if (muted) this.notice(muted, true);
    // The mute ended (a new run): its notice goes with it, unless another one replaced it.
    else if (unmuted && this.note.textContent === this.mutedText) this.notice('', false);
    if (muted) this.mutedText = muted;
    // ADR 0042, 0043: values corrected on load, said where every tab sees it.
    const corrected = warningsNotice(this.corrected ?? [], app.project?.warnings ?? []);
    this.corrected = app.project?.warnings ?? [];
    if (corrected && !muted) this.notice(corrected, false);
    this.render();
  }

  showStatus(status) {
    this.status = status.status;
    this.playing = status.playing;
    this.render();
  }

  notice(text, error) {
    this.note.textContent = text ?? '';
    this.note.title = text ?? '';
    this.note.classList.toggle('error', Boolean(error));
  }

  render() {
    const c = controls(this.power);
    this.switch.setAttribute('aria-checked', String(c.checked));
    this.switch.textContent = `⏻ ${c.label}`;
    this.switch.disabled = c.switchDisabled;
    this.line.textContent = compactStatus({ power: this.power.power, playing: this.playing, status: this.status });
    const label = projectLabel(this.project);
    this.name.textContent = label.name;
    this.name.title = this.project?.file ?? this.project?.dir ?? '';
    this.edited.style.visibility = label.edited ? 'visible' : 'hidden';
    document.title = windowTitle(this.project);
  }
}

/**
 * The project (Setup tab): a folder, its project.toml or a .signal file,
 * typed, and Open. Open… focuses its field without the app's chooser. While
 * a .signal project is edited, opening another asks "Save changes?" here
 * (the server refuses with `edited` until the person chooses).
 */
export class SignalAppProject extends AppElement {
  connectedCallback() {
    if (!this.firstChild) {
      this.field = el('input', { name: 'project', type: 'text', placeholder: 'project folder or .signal file', spellcheck: false, size: 48 });
      const open = el('button', { type: 'button', textContent: 'Open' });
      const form = el('form', { className: 'project' }, el('label', { textContent: 'Project ' }, this.field), open);
      form.addEventListener('submit', (event) => {
        event.preventDefault();
        this.open(this.field.value);
      });
      open.addEventListener('click', () => this.open(this.field.value));
      this.prompt = el('dialog', { className: 'prompt' });
      this.append(form, this.prompt);
    }
    super.connectedCallback();
  }

  open(path) {
    const text = String(path ?? '').trim();
    if (!text) return;
    this.request({ type: 'project.open', path: text }).catch(async (error) => {
      if (error.code !== 'edited') return failed(error);
      const retry = openRetry(text, error, await this.ask(error.message));
      if (retry) this.request(retry).catch(failed);
    });
  }

  /** "Save changes to <name>?" in the page: resolves to the button chosen (`save`, `cancel` or `discard`). */
  ask(text) {
    return new Promise((resolve) => {
      const buttons = PROMPT.map((b) => {
        const button = el('button', { type: 'button', textContent: b.label });
        button.addEventListener('click', () => this.prompt.close(b.id));
        return button;
      });
      this.prompt.replaceChildren(el('p', { textContent: text }), el('div', { className: 'buttons' }, ...buttons));
      this.prompt.returnValue = 'cancel';
      this.prompt.addEventListener('close', () => resolve(this.prompt.returnValue || 'cancel'), { once: true });
      this.prompt.showModal();
      buttons[0].focus();
    });
  }

  attach(connection) {
    super.attach(connection);
    this.stops.push(connection.on('app', (app) => this.app(app)));
  }

  opened() {
    this.request({ type: 'app.get' }).then((app) => this.app(app), failed);
  }

  app(app) {
    if (document.activeElement !== this.field) this.field.value = fieldValue(app.project);
  }
}

/** The status card: the last status line's fields, each at a fixed width. */
export class SignalAppStatus extends AppElement {
  connectedCallback() {
    if (!this.firstChild) {
      this.values = statusFields(null).map(([label, text]) => {
        const value = el('dd', { textContent: text });
        this.append(el('dt', { textContent: label }), value);
        return value;
      });
      this.className = 'status-fields';
    }
    super.connectedCallback();
  }

  attach(connection) {
    super.attach(connection);
    this.stops.push(connection.on('status', (status) => typeof status === 'object' && this.show(status.status)));
  }

  show(status) {
    statusFields(status).forEach(([, text], i) => {
      if (this.values[i].textContent !== text) this.values[i].textContent = text;
    });
  }
}
