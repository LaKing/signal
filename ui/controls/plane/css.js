// The plane’s style sheets: the bar’s, the plane’s own and the panels’ it holds.

import { BROWSER_CSS } from '../module-browser.js';
import { ease } from '../../lib/board-zoom.js';
import { opacity, plain, svg } from './shared.js';

/** The level bar's styles: in the plane, or docked in another element (`dockBar`). */
export const BAR_CSS = `
.bar { position: absolute; left: 8px; top: 8px; display: flex; gap: 6px; align-items: center; padding: 4px 8px; border-radius: 6px;
  background: color-mix(in srgb, var(--signal-panel, #1f232b) 88%, transparent); border: 1px solid #343b47; user-select: none; }
.bar[hidden] { display: none; }
.bar .layers { display: flex; border: 1px solid #4a5260; border-radius: 4px; overflow: hidden; }
.bar .layer { background: none; border: none; border-left: 1px solid #343b47; color: var(--signal-fg, #d6dbe4); padding: 1px 9px; font: inherit; cursor: pointer; }
.bar .layer:first-child { border-left: none; }
.bar .layer:hover:not(:disabled), .bar .layer:focus-visible { color: var(--signal-accent, #4fc3f7); outline: none; }
.bar .layer[aria-current="true"] { background: var(--signal-accent, #4fc3f7); color: #10141a; cursor: default; }
.bar .layer:disabled { color: var(--signal-muted, #8a93a3); opacity: 0.5; cursor: default; }
.bar .zoom { display: flex; align-items: center; gap: 2px; margin-left: 6px; }
.bar .zoom button { background: none; border: 1px solid #4a5260; border-radius: 4px; color: var(--signal-fg, #d6dbe4); width: 22px; padding: 0; font: inherit; line-height: 18px; cursor: pointer; }
.bar .zoom button:hover, .bar .zoom button:focus-visible { border-color: var(--signal-accent, #4fc3f7); color: var(--signal-accent, #4fc3f7); outline: none; }
.bar .level { color: var(--signal-muted, #8a93a3); min-width: 5ch; text-align: center; font-variant-numeric: tabular-nums; }
.bar .zoom-lock { margin-left: 6px; display: inline-flex; align-items: center; justify-content: center; width: 26px; height: 22px; padding: 0; background: none; border: 1px solid #4a5260; border-radius: 4px; color: var(--signal-fg, #d6dbe4); cursor: pointer; }
.bar .zoom-lock svg { width: 15px; height: 15px; fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; }
.bar .zoom-lock:hover, .bar .zoom-lock:focus-visible { border-color: var(--signal-accent, #4fc3f7); color: var(--signal-accent, #4fc3f7); outline: none; }
.bar .zoom-lock[aria-pressed="true"] { background: var(--signal-accent, #4fc3f7); border-color: var(--signal-accent, #4fc3f7); color: #10141a; }
.bar .edit-layout { margin-left: 6px; background: none; border: 1px solid #4a5260; border-radius: 4px; color: var(--signal-fg, #d6dbe4); padding: 1px 9px; font: inherit; cursor: pointer; }
.bar .edit-layout:hover:not(:disabled), .bar .edit-layout:focus-visible { border-color: var(--signal-accent, #4fc3f7); color: var(--signal-accent, #4fc3f7); outline: none; }
.bar .edit-layout[aria-pressed="true"] { background: var(--signal-accent, #4fc3f7); border-color: var(--signal-accent, #4fc3f7); color: #10141a; }
.bar .edit-layout:disabled { color: var(--signal-muted, #8a93a3); opacity: 0.5; cursor: default; }
.bar.docked { position: static; padding: 2px 8px; }
`;

export const CSS = `
${BAR_CSS}
:host { display: block; position: relative; overflow: hidden; height: 100%; outline: none; overscroll-behavior: none;
  color: var(--signal-fg, #d6dbe4); background: var(--signal-board-bg, #0e1014); font: var(--signal-font, 11px/1.3 -apple-system, BlinkMacSystemFont, "Helvetica Neue", sans-serif); }
.stage { position: absolute; inset: 0; overflow: hidden; touch-action: none; }
.world { position: absolute; left: 0; top: 0; transform-origin: 0 0; }
:host([data-panning]) .stage { cursor: move; }
.stack { position: absolute; box-sizing: border-box; background: #20242c; border: 2px solid #3a414d; border-radius: 6px; }
.stack.other { transition: none; }
/* At the Wiring level the Stack lets the Setup's cables behind it show through (the owner's, 2026-11-07). */
:host([data-level="wiring"]) .stack { background: rgb(32 36 44 / 0.6); }
:host([data-level="wiring"]) .stack .rack { opacity: 0.6; }
:host([data-level="wiring"]) .w-box { fill-opacity: 0.6; }
.fit-icon { display: inline-flex; align-items: center; justify-content: center; width: 20px; height: 20px; padding: 0; margin: 0; flex: none;
  background: none; border: none; color: var(--signal-muted, #8a93a3); opacity: 0.7; cursor: pointer; }
.fit-icon:hover, .fit-icon:focus-visible { color: var(--signal-accent, #4fc3f7); opacity: 1; outline: none; }
.fit-icon svg { width: 16px; height: 16px; fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; }
.stack-head { position: absolute; left: 0; right: 0; top: 0; display: flex; align-items: center; gap: 0.6em; padding: 0 16px; box-sizing: border-box; white-space: nowrap; overflow: hidden;
  font-size: var(--t-head, 18px); line-height: 1; letter-spacing: 0.18em; text-transform: uppercase; color: var(--signal-muted, #8a93a3); cursor: zoom-in; user-select: none; border-bottom: 1px solid #3a414d; }
.stack-head b { color: var(--signal-fg, #d6dbe4); font-weight: 600; }
.stack-head .count { margin-left: auto; font-size: var(--t-count, 13px); letter-spacing: 0.08em; }
.rack { position: absolute; left: 0; top: 0; pointer-events: none; }
.plate-blank { position: absolute; box-sizing: border-box; background: repeating-linear-gradient(135deg, #262a32 0 6px, #22262d 6px 12px); border-top: 1px solid #343a45; border-bottom: 1px solid #14161b; }
.plate-blank.wide { outline: 2px dashed var(--signal-effective, #ffb74d); outline-offset: -2px; }
.panels { position: absolute; left: 0; top: 0; }
svg.setup { position: absolute; overflow: visible; pointer-events: none; }
svg.setup text { font-family: -apple-system, BlinkMacSystemFont, "Helvetica Neue", sans-serif; }
.cable { fill: none; stroke: var(--signal-accent, #4fc3f7); stroke-width: 2.5; vector-effect: non-scaling-stroke; stroke-linecap: round; }
.cable.dashed { stroke-dasharray: 6 5; }
.cable.ghost { stroke: var(--signal-effective, #ffb74d); stroke-dasharray: 3 4; }
.port.target { stroke: var(--signal-effective, #ffb74d); stroke-width: 2.5; }
.pin { fill: var(--signal-accent, #4fc3f7); stroke: var(--signal-board-bg, #0e1014); stroke-width: 2; vector-effect: non-scaling-stroke; }
.pin.in { fill: var(--signal-meter-rms, #3ecf8e); }
.pin-label { fill: var(--signal-fg, #d6dbe4); font-size: var(--t-port, 28px); }
.box { fill: #1b1f26; stroke: #4a5260; stroke-width: 2; vector-effect: non-scaling-stroke; }
.box.absent { fill: none; stroke-opacity: 0.5; }
.box-title { fill: var(--signal-fg, #d6dbe4); font-size: var(--t-title, 34px); font-weight: 600; }
.box-note { fill: var(--signal-clip, #ff5252); font-size: var(--t-kind, 20px); }
.box-kind { fill: var(--signal-muted, #8a93a3); font-size: var(--t-kind, 20px); letter-spacing: 0.12em; }
/* ADR 0052 phase 4: a device's clock badge; locking pulses, suspect in the warning colour, absent in the clip colour. */
.box-badge { fill: var(--signal-muted, #8a93a3); font-size: var(--t-kind, 20px); letter-spacing: 0.04em; pointer-events: all; }
.box-badge.clock, .box-badge.locked { fill: var(--signal-accent, #4fc3f7); }
.box-badge.locking, .box-badge.starting { animation: badge-pulse 1.2s ease-in-out infinite; }
.box-badge.suspect { fill: var(--signal-effective, #ffb74d); }
.box-badge.absent { fill: var(--signal-clip, #ff5252); }
@keyframes badge-pulse { 50% { opacity: 0.35; } }
.port { fill: #232832; stroke: #39404c; stroke-width: 1; vector-effect: non-scaling-stroke; }
.port.bound { stroke: var(--signal-accent, #4fc3f7); stroke-width: 1.5; }
.port-name { fill: var(--signal-fg, #d6dbe4); font-size: var(--t-port, 28px); }
.port-role { fill: var(--signal-accent, #4fc3f7); font-size: var(--t-role, 24px); font-weight: 600; }
.jack { fill: #0e1014; stroke: var(--signal-muted, #8a93a3); stroke-width: 1.5; vector-effect: non-scaling-stroke; }
.jack.bound { stroke: var(--signal-accent, #4fc3f7); fill: var(--signal-accent, #4fc3f7); }
.endpoint { fill: none; stroke: var(--signal-muted, #8a93a3); stroke-width: 1.5; stroke-dasharray: 5 4; vector-effect: non-scaling-stroke; }
.endpoint-text { fill: var(--signal-muted, #8a93a3); font-size: var(--t-port, 28px); }
.tray { fill: #181b21; stroke: #4a5260; stroke-dasharray: 6 4; stroke-width: 1.5; vector-effect: non-scaling-stroke; }
.tray-text { fill: var(--signal-muted, #8a93a3); font-size: var(--t-port, 28px); }
.others { fill: #181b21; stroke: #4a5260; stroke-width: 1.5; vector-effect: non-scaling-stroke; }
.others-head { pointer-events: all; cursor: pointer; outline: none; }
.others-head rect { fill: transparent; }
.others-head:hover .box-title, .others-head:focus-visible .box-title { fill: var(--signal-accent, #4fc3f7); }
.others-head:focus-visible rect { stroke: var(--signal-accent, #4fc3f7); stroke-width: 1.5; vector-effect: non-scaling-stroke; }
.small { fill: #1b1f26; stroke: #39404c; stroke-width: 1; vector-effect: non-scaling-stroke; }
.small-name { fill: var(--signal-fg, #d6dbe4); font-size: var(--t-small, 26px); }
.small-kind { fill: var(--signal-muted, #8a93a3); font-size: var(--t-kind, 20px); }
/* Edit layout (ADR 0051 §6): the project's panel page in its editor, over the plane. */
.editor { position: absolute; inset: 0; z-index: 6; display: flex; flex-direction: column; background: var(--signal-bg, #15181d); }
.editor-body { flex: 1; display: block; min-height: 0; overflow: auto; background: var(--signal-bg, #15181d); }
.notes { position: absolute; left: 8px; bottom: 8px; max-width: 60%; display: grid; gap: 2px; pointer-events: none; }
.notes p { margin: 0; padding: 3px 6px; border-radius: 4px; background: color-mix(in srgb, var(--signal-panel, #1f232b) 90%, transparent); font: 11px/1.4 ui-monospace, Menlo, monospace; }
.notes p.error { color: var(--signal-clip, #ff5252); }
.notes p.warning { color: var(--signal-effective, #ffb74d); }
/* ADR 0051 phase 2: the Wiring level (the back of the rack) and the Control plane (the sheet under a front panel), each Stack's, in its coordinates. */
svg.wiring, svg.control, svg.engine, svg.drag { position: absolute; left: 0; top: 0; width: 1px; height: 1px; overflow: visible; pointer-events: none; }
svg.wiring text, svg.control text, svg.engine text { font-family: -apple-system, BlinkMacSystemFont, "Helvetica Neue", sans-serif; }
.w-box { fill: #13161b; stroke: #2e343e; stroke-width: 1.5; vector-effect: non-scaling-stroke; }
/* The engine package (2026-11-03): one drawing at the Wiring, Control and Engine layers, the same place and pins. */
.pkg-body { fill: #232832; stroke: #7a8496; stroke-width: 1.5; vector-effect: non-scaling-stroke; }
.pkg-top { fill: #2d3440; pointer-events: none; }
.pkg-title { fill: var(--signal-fg, #d6dbe4); font-weight: 600; letter-spacing: 0.08em; pointer-events: none; }
.pkg-pin { fill: var(--signal-board-bg, #0e1014); stroke-width: 2; vector-effect: non-scaling-stroke; }
/* Every chip's pin at every layer (the owner's, 2026-11-04): a connected one filled in its kind's colour, a free one a ring round a black hole. */
.pkg-pin.connected, .e-pin.connected { fill: var(--k, #9aa4b2); }
/* Hover titles where nothing lies under it: at the Engine its body and pins, at the Wiring its pins (at Control a front panel's piano roll may lie under it). */
.pkg-engine .pkg-body, .pkg-engine .pkg-pin, .pkg-wiring .pkg-pin, .pkg-param, .pkg-auto { pointer-events: all; }
.pkg-param { fill: var(--signal-effective, #ffb74d); stroke: var(--signal-board-bg, #0e1014); stroke-width: 1.5; vector-effect: non-scaling-stroke; }
.pkg-auto { fill: #b39ddb; stroke: var(--signal-board-bg, #0e1014); stroke-width: 1.5; vector-effect: non-scaling-stroke; }
.pkg-pin.selected { stroke: var(--signal-focus, #5aa9ff); stroke-width: 4; }
/* A free pin is quiet until its instrument is under the pointer or selected, or a cable is being drawn: 31 of a rack's 48 pins are free (2026-12-26). */
.pkg-wiring .pkg-pin:not(.connected):not(.selected) { opacity: 0.25; }
.pkg-wiring .pkg-pin-label.free { opacity: 0; }
.near .pkg-pin:not(.connected), .cabling .pkg-pin:not(.connected), .near .pkg-pin-label.free, .cabling .pkg-pin-label.free { opacity: 1; }
.pin-tag { position: absolute; z-index: 5; pointer-events: none; padding: 2px 7px; border-radius: 4px; background: #0e1014e6; border: 1px solid #3a414d; color: var(--signal-fg, #d6dbe4); font-size: 12px; white-space: nowrap; }
.pkg-pin-label { fill: var(--signal-fg, #d6dbe4); font-size: var(--w-port, 12px); pointer-events: none; }
.pkg-control .pkg-pin-label { font-size: 9px; fill: var(--signal-muted, #8a93a3); }
.w-box.selected { stroke: var(--signal-focus, #5aa9ff); stroke-width: 2.5; }
.w-title { fill: var(--signal-muted, #8a93a3); font-size: var(--w-title, 16px); letter-spacing: 0.16em; font-weight: 600; }
.w-port { fill: var(--signal-board-bg, #0e1014); stroke-width: 2; vector-effect: non-scaling-stroke; }
.w-port.selected { stroke-width: 4; }
.w-port-label { fill: var(--signal-fg, #d6dbe4); font-size: var(--w-port, 12px); }
.w-cable { fill: none; stroke-width: 2.5; vector-effect: non-scaling-stroke; stroke-linecap: round; stroke-linejoin: round; }
.w-cable.selected, .c-auto.selected, .c-leg.selected { stroke-width: 5; filter: drop-shadow(0 0 3px currentColor); }
.w-junction { stroke: none; }
.w-edge { fill: var(--signal-accent, #4fc3f7); stroke: var(--signal-board-bg, #0e1014); stroke-width: 2; vector-effect: non-scaling-stroke; }
.w-edge.in { fill: var(--signal-meter-rms, #3ecf8e); }
/* The colour standard (the owner's decision of 2026-11-04): one colour per kind of cable (ui/lib/plane-wiring.js CABLE_KINDS); amber stays a control's (a knob's) own. */
.k-audio { --k: var(--signal-accent, #4fc3f7); } .k-control { --k: #b39ddb; } .k-gate { --k: #ff6b6b; } .k-frequency { --k: #c6e05a; }
.k-events { --k: var(--signal-meter-rms, #3ecf8e); } .k-vector { --k: #f48fb1; } .k-generic { --k: #9aa4b2; }
:is(.k-audio, .k-control, .k-gate, .k-frequency, .k-events, .k-vector, .k-generic) { stroke: var(--k); color: var(--k); }
.w-junction, .e-junction { fill: var(--k, #9aa4b2); }
.c-sheet { fill: #0f1d17; stroke: #24412f; stroke-width: 1; vector-effect: non-scaling-stroke; }
.c-footprint { fill: color-mix(in srgb, var(--signal-effective, #ffb74d) 7%, #13241c); stroke: none; }
.c-leg { fill: none; stroke: var(--signal-effective, #ffb74d); stroke-width: 1; vector-effect: non-scaling-stroke; opacity: 0.45; color: var(--signal-effective, #ffb74d); }
.c-leg.reads { stroke: var(--signal-meter-rms, #3ecf8e); }
.c-via { fill: var(--signal-effective, #ffb74d); opacity: 0.6; }
.c-via.selected, .c-pin.selected { stroke: var(--signal-focus, #5aa9ff); stroke-width: 2; vector-effect: non-scaling-stroke; }
.c-auto { fill: none; stroke-width: 2.5; vector-effect: non-scaling-stroke; stroke-linejoin: round; }
.c-auto.inner { stroke-width: 1.75; opacity: 0.85; }
.c-pin { fill: var(--signal-effective, #ffb74d); stroke: var(--signal-board-bg, #0e1014); stroke-width: 1.5; vector-effect: non-scaling-stroke; }
.c-auto-pin { fill: #b39ddb; stroke: var(--signal-board-bg, #0e1014); stroke-width: 1.5; vector-effect: non-scaling-stroke; }
.c-auto-label { fill: var(--signal-muted, #8a93a3); font-size: 9px; }
.c-edge { fill: #b39ddb; stroke: var(--signal-board-bg, #0e1014); stroke-width: 2; vector-effect: non-scaling-stroke; }
.c-edge.edge-out { fill: var(--signal-effective, #ffb74d); }
.c-readout-text { fill: var(--signal-effective, #ffb74d); font-size: 9px; font-variant-numeric: tabular-nums; }
.c-readout-track { fill: #2a2f38; }
.c-readout-fill { fill: var(--signal-effective, #ffb74d); }
/* The Engine layer (2026-11-03): each instrument's inside in its rectangle, the cards in the Deck's look; colours written out (WebKit). */
.e-frame { fill: none; stroke: #3a414d; stroke-width: 1; vector-effect: non-scaling-stroke; }
.e-title { fill: var(--signal-muted, #8a93a3); font-size: var(--w-title, 16px); letter-spacing: 0.16em; font-weight: 600; opacity: 0.7; }
.e-card { fill: #161a20; stroke: #3d4552; stroke-width: 1.5; vector-effect: non-scaling-stroke; }
.e-card.composite { stroke: var(--signal-muted, #8a93a3); stroke-width: 2; }
.e-head { fill: #212733; pointer-events: none; }
/* Hover titles: the cards, pins and wires take the pointer (it still reaches the stage: pan, wheel and menu are the Deck's). */
.e-card, .e-pin { pointer-events: all; }
.e-wire { pointer-events: stroke; }
.e-name { fill: var(--signal-fg, #d6dbe4); font-weight: 600; }
.e-module, .e-pin-label { fill: var(--signal-muted, #8a93a3); }
.e-pin { fill: var(--signal-board-bg, #0e1014); stroke-width: 1.5; vector-effect: non-scaling-stroke; }
.e-wire { fill: none; stroke-width: 2; vector-effect: non-scaling-stroke; stroke-linecap: round; stroke-linejoin: round; }
/* The control signal into the engine, in the Control layer's amber: a bound parameter's leg from the package's connector. */
.e-bind { stroke: var(--signal-effective, #ffb74d); } .e-junction.e-bind-dot { fill: var(--signal-effective, #ffb74d); }
.e-pin.e-bind-pin, .e-pin.connected.e-bind-pin { fill: var(--signal-effective, #ffb74d); stroke: var(--signal-board-bg, #0e1014); }
.e-junction { stroke: none; }
.e-plain { fill: #1d232c; pointer-events: none; }
.e-pin-label.halo { stroke: #1d232c; stroke-linejoin: round; paint-order: stroke; }
.e-inside .e-card { fill: #1b2028; }
.e-inside .e-wire, .e-inside .e-card, .e-inside .e-pin { vector-effect: none; }
.e-inside[data-faint] .e-card, .e-inside[data-faint] .e-pin, .e-inside[data-faint] .e-wire { pointer-events: none; }
/* The Engine's selection (step 3), as Wiring's: a glow, the card's edge and a pin in the focus colour (inside a chip a line keeps its width at scale). */
.e-wire.selected { stroke-width: 4; filter: drop-shadow(0 0 3px currentColor); }
/* A selected net followed (the owner's, 2026-11-04): everything else steps back, at every layer and depth. */
svg[data-net] :is(.e-wire, .w-cable, .c-leg, .c-auto):not(.selected) { opacity: 0.18; }
svg[data-net] :is(.e-pin, .pkg-pin, .pkg-param, .pkg-auto, .c-pin, .c-auto-pin, .c-via, .w-junction, .e-junction):not(.selected) { opacity: 0.35; }
.e-card.selected { stroke: var(--signal-focus, #5aa9ff); stroke-width: 3; }
.e-pin.selected { stroke: var(--signal-focus, #5aa9ff); stroke-width: 3; }
.stage[data-engine-edit] .e-pin { cursor: crosshair; }
/* No dashed lines (the owner's rule): the cable being drawn is a plain line. */
.rubber { fill: none; stroke: var(--signal-focus, #5aa9ff); }
.drop-hint { fill: none; stroke: var(--signal-focus, #5aa9ff); }
.chooser { position: absolute; z-index: 5; width: min(640px, calc(100% - 16px)); overflow: hidden; display: grid; grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)); padding: 4px; border-radius: 6px; background: var(--signal-panel, #1f232b); border: 1px solid #3a414d; box-shadow: 0 6px 20px #0008; }
.chooser-title { grid-column: 1 / -1; padding: 2px 6px 4px; color: var(--signal-muted, #8a93a3); }
.chooser button { text-align: left; background: none; border: none; color: var(--signal-fg, #d6dbe4); padding: 3px 6px; font: 11px/1.4 ui-monospace, Menlo, monospace; border-radius: 4px; cursor: pointer; }
.chooser button:hover, .chooser button:focus-visible { background: #2c3340; outline: none; }
.notes p.said { color: var(--signal-fg, #d6dbe4); }
/* The sidebar (the owner's, 2026-11-04): a fixed column at the plane's left, the stage beside it, its content scrolling inside it. */
.stage { left: 280px; }
.side { position: absolute; left: 0; top: 0; bottom: 0; width: 280px; box-sizing: border-box; overflow: auto; padding: 10px 12px 16px;
  background: var(--signal-board-bg, #0e1014); border-right: 1px solid #3a414d; overscroll-behavior: contain; z-index: 3; }
.side header { display: flex; align-items: flex-start; gap: 8px; }
.side h2 { flex: 1; margin: 0; font-size: 13px; font-weight: 600; overflow-wrap: anywhere; }
.side h3 { margin: 14px 0 4px; font-size: 10px; font-weight: 600; letter-spacing: 0.1em; text-transform: uppercase; color: var(--signal-muted, #8a93a3); }
.side-sub { margin: 4px 0 0; color: var(--signal-muted, #8a93a3); overflow-wrap: anywhere; }
.side dl { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 2px 10px; margin: 10px 0 0; }
.side dt { color: var(--signal-muted, #8a93a3); } .side dd { margin: 0; overflow-wrap: anywhere; }
.side-close { background: none; border: none; color: var(--signal-muted, #8a93a3); font-size: 16px; line-height: 1; cursor: pointer; padding: 0 2px; }
.side-close:hover { color: var(--signal-fg, #d6dbe4); }
.side-link { display: block; width: 100%; text-align: left; background: none; border: none; border-radius: 3px; padding: 2px 4px; color: var(--signal-accent, #4fc3f7);
  font: inherit; cursor: pointer; overflow-wrap: anywhere; }
.side-link:hover, .side-link:focus-visible { background: #1c2129; outline: none; }
.side-action { margin-top: 14px; background: var(--signal-knob, #262b34); border: 1px solid var(--signal-knob-edge, #3a414d); border-radius: 4px; color: var(--signal-fg, #d6dbe4);
  font: inherit; padding: 4px 10px; cursor: pointer; }
@media (prefers-reduced-motion: reduce) { .world { transition: none; } }
/* The schematic's Add module browser, for Add module… at the Engine (its preview frames plain, no dashed line). */
${BROWSER_CSS}
.browser .preview .frame-box { border-style: solid; }
/* Its schematic preview in the schematic's look, kept apart from the Setup's own .box, .pin and .pin-label. */
.browser svg.preview-svg .box { fill: #161a20; stroke: #3d4552; stroke-width: 1.5; stroke-dasharray: none; vector-effect: non-scaling-stroke; }
.browser svg.preview-svg .composite > .box { stroke: var(--signal-muted, #8a93a3); stroke-width: 2; }
.browser svg.preview-svg .frame { fill: none; stroke: #5b6474; vector-effect: non-scaling-stroke; }
.browser svg.preview-svg .pins > .box { fill: none; stroke: #2a2f38; }
.browser svg.preview-svg .name { fill: var(--signal-fg, #d6dbe4); font-weight: 600; font-size: 12px; }
.browser svg.preview-svg .module { fill: var(--signal-muted, #8a93a3); font-size: 10px; }
.browser svg.preview-svg .pin-label { fill: var(--signal-muted, #8a93a3); font-size: 9px; }
.browser svg.preview-svg .pin { fill: #2a2f38; stroke: var(--signal-muted, #8a93a3); stroke-width: 1; vector-effect: non-scaling-stroke; }
.browser svg.preview-svg .pin.signal { stroke: var(--signal-accent, #4fc3f7); } .browser svg.preview-svg .pin.events { stroke: var(--signal-meter-rms, #3ecf8e); } .browser svg.preview-svg .pin.vector { stroke: var(--signal-effective, #ffb74d); }
.browser svg.preview-svg .pin.parameter:not(.connected) { stroke: var(--signal-muted, #8a93a3); }
.browser svg.preview-svg .wire { fill: none; stroke: var(--signal-accent, #4fc3f7); stroke-width: 1.5; vector-effect: non-scaling-stroke; }
.browser svg.preview-svg .wire.events { stroke: var(--signal-meter-rms, #3ecf8e); } .browser svg.preview-svg .wire.vector { stroke: var(--signal-effective, #ffb74d); }
`;

/** ADR 0032: a held card's look (its placeholder over it), in the Stack's shadow root and in an include's (ADR 0035 §10). */
export const HELD_PANEL_CSS = `
[data-held] { position: relative; background: transparent !important; border-color: transparent !important; box-shadow: none !important; }
[data-held]::before, [data-held]::after { visibility: hidden !important; }
[data-held] :not(.held-note, .held-note *) { visibility: hidden !important; }
.held-note { position: absolute; inset: 0; z-index: 1; display: flex; gap: .6rem; align-items: center; padding: 0 .75rem; box-sizing: border-box; border: 1px dashed var(--signal-track, #2a2f38); border-radius: 8px; background: var(--signal-bg, #15181d); color: var(--signal-muted, #8a93a3); font: 12px/1.3 -apple-system, BlinkMacSystemFont, sans-serif; overflow: hidden; white-space: nowrap; visibility: visible !important; }
.held-note span { flex: 1; overflow: hidden; text-overflow: ellipsis; }
.held-note button { font: inherit; color: var(--signal-fg, #d6dbe4); background: var(--signal-track, #2a2f38); border: 1px solid var(--signal-muted, #8a93a3); border-radius: 3px; padding: .1rem .6rem; cursor: pointer; }
`;

/** A front panel's shadow root CSS: the panel's cards placed by the plane, the panel's own look otherwise. */
export const PANEL_CSS = `
:host { display: block; position: absolute; left: 0; top: 0; contain: layout style; }
.face-panel { position: relative; font: var(--signal-font, 11px/1.3 -apple-system, BlinkMacSystemFont, "Helvetica Neue", sans-serif); color: var(--signal-fg, #d6dbe4); }
.face-panel > .signal-cards { display: block !important; position: relative; margin: 0; padding: 0; }
.face-panel > .signal-cards > * { position: absolute !important; left: 0; top: 0; margin: 0 !important; box-sizing: border-box; transform-origin: 0 0; }
.face-note { margin: 0; padding: 4px 6px; font: 11px/1.4 ui-monospace, Menlo, monospace; color: var(--signal-clip, #ff5252); }
.face-note:empty { display: none; }
/* ADR 0051 phase 2: at Control the opened instrument's panel is x-rayed: its controls live and whole, its decoration gone, the sheet under it showing. */
.face-panel > .signal-cards > [data-xray] { background: transparent !important; border-color: transparent !important; border-image: none !important; box-shadow: none !important; }
.face-panel > .signal-cards > [data-xray]::before, .face-panel > .signal-cards > [data-xray]::after { display: none !important; }
[data-xray] .signal-group { background: transparent !important; border-color: transparent !important; box-shadow: none !important; }
[data-xray] signal-piano-roll, [data-xray] signal-step-grid, [data-xray] p { opacity: 0.08; pointer-events: none; }
/* ADR 0046 §5: the open slot card is one box here (its own CSS makes it display: contents in a grid): its header above its part, as theme.css places it on a plate. */
.face-panel > .signal-cards > signal-slot[data-card] { display: flex !important; flex-direction: column; gap: 0.6rem; }
.face-panel > .signal-cards > signal-slot[data-card] > .signal-cards { display: grid; }
/* ADR 0032: a card another window holds keeps its place, nothing of it drawn but its placeholder. */
${HELD_PANEL_CSS}.face-panel > .signal-cards > [data-faded] .held-note { visibility: hidden !important; pointer-events: none; }
`;
