// <signal-app-meters> and <signal-app-messages>.

import { appNotes, messageLines } from '../lib/messages.js';
import { retryMessage, revertMessage, unsavedLine } from '../../lib/unsaved.js';
import { AppElement, el, failed } from './element.js';

/** The messages card's lines: the newest, at a fixed height. */
const MESSAGE_LINES = 6;

/** The output meters (`out 1 → 1`) and the Setup's input meters, in a box of fixed height. */
export class SignalAppMeters extends AppElement {
  attach(connection) {
    super.attach(connection);
    this.stops.push(connection.on('describe', (description) => this.described(description)));
    if (connection.description) this.described(connection.description);
  }

  described(description) {
    const meters = description.meters ?? { output: [], input: [] };
    const key = JSON.stringify(meters);
    if (key === this.shown) return;
    // Stopped, `describe` lists no meters: the last ones stay, at rest, so
    // a restart or the power switch does not rebuild the card ("Stable layout").
    if (this.shown && (meters.output ?? []).length + (meters.input ?? []).length === 0) return;
    const row = (source, list, label) =>
      list.map((m, i) => el('signal-meter', { source, channel: String(m.channel ?? i), label: label(m, i), floor: '-60' }));
    const output = row('output', meters.output ?? [], (m, i) => m.label ?? `out ${i + 1}`);
    const input = row('input', meters.input ?? [], (_, i) => `in ${i + 1}`);
    this.replaceChildren(
      el('div', { className: 'meters' }, ...output, ...input),
      output.length + input.length === 0 ? el('p', { className: 'muted', textContent: 'Meters appear while playing.' }) : null,
    );
    this.shown = key;
  }
}

/**
 * The live reload and diagnostics: the last refusal or notice, the
 * project's diagnostics, the run's notes, the Setup file's problems, and
 * the unsaved parameters' line, in a card of fixed height.
 */
export class SignalAppMessages extends AppElement {
  connectedCallback() {
    if (!this.firstChild) {
      this.reload = el('div', { className: 'reload line' });
      // The project's unsaved parameters (docs/ui-controls.md "Unsaved"):
      // its row is always there, shown or not.
      this.unsavedText = el('span', { className: 'line' });
      const every = (message, which) => () => {
        for (const p of (this.unsavedState?.parameters ?? []).filter(which)) {
          this.request(message(p.address)).catch((error) => error.code !== 'not-unsaved' && failed(error));
        }
      };
      const retry = el('button', { type: 'button', textContent: 'Retry all' });
      retry.addEventListener('click', every(retryMessage, (p) => p.control));
      const revert = el('button', { type: 'button', textContent: 'Revert all' });
      revert.addEventListener('click', every(revertMessage, () => true));
      this.unsaved = el('div', { className: 'unsaved', role: 'status' }, this.unsavedText, retry, revert);
      this.unsaved.style.visibility = 'hidden';
      this.list = el('ul', { className: 'messages' });
      this.notes = [];
      this.events = [];
      this.append(this.reload, this.unsaved, this.list);
      this.errored = (event) => this.event(event.detail, 'warn');
      this.noticed = (event) => this.event(event.detail, '');
      window.addEventListener('signal-app-error', this.errored);
      window.addEventListener('signal-app-notice', this.noticed);
    }
    super.connectedCallback();
  }

  disconnectedCallback() {
    window.removeEventListener('signal-app-error', this.errored);
    window.removeEventListener('signal-app-notice', this.noticed);
    super.disconnectedCallback();
  }

  attach(connection) {
    super.attach(connection);
    this.stops.push(connection.on('app', (app) => this.app(app)));
    this.stops.push(connection.on('reload', (r) => this.line(r.message, false)));
    this.stops.push(connection.on('reload.error', (r) => this.line(r.message, true)));
    this.stops.push(connection.on('unsaved', (u) => this.showUnsaved(u)));
    this.stops.push(connection.on('describe', (d) => d.unsaved && this.showUnsaved(d.unsaved)));
    if (connection.unsaved) this.showUnsaved(connection.unsaved);
  }

  /** "N unsaved parameters — last error", its space kept when nothing is unsaved. */
  showUnsaved(state) {
    this.unsavedState = state;
    const line = unsavedLine(state);
    this.unsavedText.textContent = line;
    this.unsavedText.title = line;
    this.unsaved.style.visibility = line ? 'visible' : 'hidden';
  }

  opened() {
    this.request({ type: 'app.get' }).then((app) => this.app(app), failed);
  }

  line(message, error) {
    this.reload.textContent = message ? `Live reload: ${message}` : '';
    this.reload.title = this.reload.textContent;
    this.reload.classList.toggle('error', Boolean(error));
  }

  event(text, className) {
    this.events = [{ text, className }, ...this.events].slice(0, MESSAGE_LINES);
    this.draw();
  }

  app(app) {
    this.line(app.reload?.message, app.reload?.error);
    this.notes = appNotes(app);
    this.draw();
  }

  /** The muted note first, then the newest lines, at most `MESSAGE_LINES`, each cut to one line (all of it in its tooltip). */
  draw() {
    const items = messageLines(this.events, this.notes, MESSAGE_LINES);
    this.list.replaceChildren(...items.map(({ text, className }) => el('li', { className, textContent: text, title: text })));
  }
}
