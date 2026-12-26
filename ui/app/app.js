// Signal.app's window (ADR 0023 §2, M2.8-4, M2.8-11, M2.8-12): one page, web
// components over the page's connection to the app's server. The toolbar
// (power switch, tabs, the project's name with "Edited", the status) is
// always there; the project plays while the power is on, and starts and stops
// from its own panel (ADR 0033), so there is no Play or Stop: Project ▸
// Restart from Files plays it again from frame 0 (`transport.play`). The tabs
// are the project's panel, the parameters (status, meters, messages and the
// parameter list) and the setup (the project folder and the interface
// setup), switched without a reload or a new connection. The app's own
// messages (`app`, `status`, `app.power`, `transport.*`, `project.open`,
// `project.save`) are in docs/ui-protocol.md "Signal.app". Plain ES modules, no build step.
// Every text from the server goes in with textContent, never as HTML.
// Nothing here changes size with a value (docs/ui-controls.md "Stable layout").

import { connectPlaneCards } from './lib/cards.js';
import { SignalAppProject, SignalAppStatus, SignalAppToolbar } from './elements/toolbar.js';
import { SignalAppContextMenu } from './elements/menu.js';
import { SignalAppMessages, SignalAppMeters } from './elements/messages.js';
import { SignalAppParameters } from './elements/parameters.js';
import { SignalAppSnapshots } from './elements/snapshots.js';
import '../controls/meter.js';
import '../controls/plane.js';

export { el } from './elements/element.js';
export { SignalAppToolbar, SignalAppProject, SignalAppStatus } from './elements/toolbar.js';
export { SignalAppMeters, SignalAppMessages } from './elements/messages.js';
export { SignalAppParameters } from './elements/parameters.js';
export { SignalAppSnapshots } from './elements/snapshots.js';
export { SignalAppContextMenu } from './elements/menu.js';

for (const [name, element] of [
  ['signal-app-toolbar', SignalAppToolbar],
  ['signal-app-project', SignalAppProject],
  ['signal-app-status', SignalAppStatus],
  ['signal-app-context-menu', SignalAppContextMenu],
  ['signal-app-meters', SignalAppMeters],
  ['signal-app-messages', SignalAppMessages],
  ['signal-app-parameters', SignalAppParameters],
  ['signal-app-snapshots', SignalAppSnapshots],
]) {
  customElements.get(name) ?? customElements.define(name, element);
}

// ADR 0032, 0051 §11: the main window's cards are its plane's front panels;
// it says it is ready, is told which cards other windows hold, and moves a
// card from a front panel's menu (./lib/cards.js).
if (globalThis.document?.querySelector) {
  const plane = document.querySelector('signal-plane');
  connectPlaneCards(plane);
  const planeBar = document.querySelector('signal-app-toolbar')?.planeBar;
  if (planeBar) plane.dockBar(planeBar);
}
