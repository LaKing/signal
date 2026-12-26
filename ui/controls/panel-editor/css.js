// The styles of Edit layout.

import { ENTRY_CSS } from '../entry-field.js';

/** The editor's tools card, in <signal-panel>'s shadow root: fixed sizes throughout. */
export const EDITOR_CSS = `
.tools { box-sizing: border-box; height: 13.5rem; margin: 0 0 .75rem; padding: .5rem 1rem; border-radius: 10px; background: var(--signal-panel, #1f232b); border: 1px dashed var(--signal-focus, #5aa9ff); overflow: hidden; display: flex; flex-direction: column; gap: .35rem; font-size: 11px; }
.tools .line { display: flex; gap: .4rem; align-items: center; height: 1.6rem; white-space: nowrap; }
.tools button, .tools input, .tools select { box-sizing: border-box; height: 1.5rem; font: inherit; color: var(--signal-fg, #d6dbe4); background: var(--signal-track, #2a2f38); border: 1px solid var(--signal-muted, #8a93a3); border-radius: 3px; }
.tools button { flex: none; width: 9ch; padding: 0 .3em; overflow: hidden; text-overflow: ellipsis; cursor: pointer; }
.tools button.long { width: 14ch; }
.tools button.remove-card { width: 22ch; }
.tools button[disabled] { opacity: .4; cursor: default; }
.tools input[type="text"], .tools input:not([type]) { flex: none; width: 16ch; padding: 0 .3em; }
.tools input.search { width: 28ch; }
.tools label { flex: none; display: flex; gap: .3em; align-items: center; color: var(--signal-muted, #8a93a3); }
.tools .sep { flex: none; width: .6rem; }
.tools .message { flex: 1 1 0; min-width: 0; overflow: hidden; text-overflow: ellipsis; color: var(--signal-effective, #ffb74d); }
.tools .address { flex: none; width: 24ch; overflow: hidden; text-overflow: ellipsis; color: var(--signal-accent, #4fc3f7); font-family: ui-monospace, Menlo, monospace; }
.tools .readout { position: relative; display: inline-block; box-sizing: border-box; width: 11ch; height: 1.5rem; line-height: 1.5rem; padding: 0 .3em; border: 1px solid var(--signal-muted, #8a93a3); border-radius: 3px; overflow: hidden; white-space: pre; font-variant-numeric: tabular-nums; cursor: text; }
.tools .results { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); grid-template-rows: repeat(2, 1.5rem); gap: .3rem .6rem; margin: 0; padding: 0; list-style: none; }
.tools .results button { width: 100%; text-align: left; font-family: ui-monospace, Menlo, monospace; }
.tools .results button[aria-pressed="true"] { border-color: var(--signal-accent, #4fc3f7); color: var(--signal-accent, #4fc3f7); }
.tools .more { flex: none; width: 14ch; color: var(--signal-muted, #8a93a3); }
.marker { position: fixed; z-index: 10; pointer-events: none; box-sizing: border-box; border: 2px solid var(--signal-accent, #4fc3f7); border-radius: 6px; }
.caret { position: fixed; z-index: 11; pointer-events: none; width: 3px; background: var(--signal-accent, #4fc3f7); }
${ENTRY_CSS}`;
