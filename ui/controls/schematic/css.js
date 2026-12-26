// The styles of <signal-schematic>.

import { ENTRY_CSS } from '../entry-field.js';
import { EDITOR_CSS } from '../schematic-editor.js';
import { MENU_CSS } from '../context-menu.js';
import { BOARD_CSS } from '../schematic-board.js';

export const CSS = `
:host { display: block; position: relative; overflow: hidden; overscroll-behavior: none; height: 100%; outline: none; --side-width: 300px;
  color: var(--signal-fg, #d6dbe4); background: var(--signal-bg, #16181d);
  font: var(--signal-font, 11px/1.3 -apple-system, BlinkMacSystemFont, "Helvetica Neue", sans-serif); }
:host([side-collapsed]) { --side-width: 28px; }
/* Everything right of the sidebar: the schematic's toolbar, then the drawing area below it (2026-10-22: nothing lies over the drawing). */
.main { position: absolute; top: 0; right: 0; bottom: 0; left: var(--side-width); display: flex; flex-direction: column; }
/* The drawing area. Its size changes only with the element's or the sidebar's collapse. */
.stage { position: relative; flex: 1; min-height: 0; overflow: hidden; }
svg { position: absolute; inset: 0; width: 100%; height: 100%; display: block; touch-action: none; user-select: none; -webkit-user-select: none; }
.box { fill: var(--signal-card, #161a20); stroke: var(--signal-card-edge, #3d4552); stroke-width: 1.5; vector-effect: non-scaling-stroke; }
/* A card's header band (the Deck's look): its name and module on it. */
.head { fill: var(--signal-card-head, #212733); pointer-events: none; }
.open > .head { opacity: var(--title, 1); }
.muted > .head, .slot.empty > .head { fill: none; }
.composite > .box { stroke: var(--signal-muted, #8a93a3); stroke-width: 2; }
.composite > .frame { fill: none; stroke: color-mix(in srgb, var(--signal-muted, #8a93a3) 55%, transparent); vector-effect: non-scaling-stroke; }
.open > .box { fill: var(--signal-bg, #16181d); }
.pins > .box { fill: none; stroke: var(--signal-track, #2a2f38); }
/* A panel control (2026-10-29, ui/lib/schematic-controls.js): a compact box in the panel's tint, apart from the modules' boxes; one that writes amber, one that reads green. */
.control > .box { fill: color-mix(in srgb, var(--signal-effective, #ffb74d) 9%, var(--signal-panel, #1f232b)); stroke: var(--signal-effective, #ffb74d); stroke-width: 1.5; }
.control > .band { fill: color-mix(in srgb, var(--signal-effective, #ffb74d) 26%, transparent); stroke: none; }
.control.reader > .box { fill: color-mix(in srgb, var(--signal-meter-rms, #3ecf8e) 9%, var(--signal-panel, #1f232b)); stroke: var(--signal-meter-rms, #3ecf8e); }
.control.reader > .band { fill: color-mix(in srgb, var(--signal-meter-rms, #3ecf8e) 26%, transparent); }
.control-label { fill: var(--signal-fg, #d6dbe4); font-weight: 600; }
.control-value { fill: var(--signal-muted, #8a93a3); font-variant-numeric: tabular-nums; }
.glyph-track { fill: none; stroke: var(--signal-muted, #8a93a3); stroke-width: 1.2; vector-effect: non-scaling-stroke; }
.glyph-track.on { fill: color-mix(in srgb, var(--signal-effective, #ffb74d) 35%, transparent); }
.glyph-mark { fill: var(--signal-effective, #ffb74d); stroke: var(--signal-effective, #ffb74d); stroke-width: 2; vector-effect: non-scaling-stroke; }
.reader .glyph-mark { fill: var(--signal-meter-rms, #3ecf8e); stroke: var(--signal-meter-rms, #3ecf8e); }
.glyph-mark.unknown { opacity: 0.45; }
.glyph-thin { stroke: var(--signal-track, #2a2f38); stroke-width: 1; vector-effect: non-scaling-stroke; }
.glyph-line { fill: none; stroke: var(--signal-meter-rms, #3ecf8e); stroke-width: 1.2; vector-effect: non-scaling-stroke; }
/* A control's binding to what it sets or reads: a thin, faint line, as the Deck's Control legs (2026-11-02: no dotted lines), not a connection of the project (never hit). */
path.wire.binding, path.wire.tone-leg { stroke: var(--signal-effective, #ffb74d); stroke-width: 1; stroke-linecap: round; opacity: 0.45; pointer-events: none; }
/* The target of an open context menu. */
.hover > .box { stroke: var(--signal-fg, #d6dbe4); stroke-width: 2; }
/* The selection (2026-10-17): strokes and a glow only, nothing moves. A box: a thick focus-coloured border with a halo. */
.selected > .box { stroke: var(--signal-focus, #5aa9ff); stroke-width: 3; filter: drop-shadow(0 0 4px var(--signal-focus, #5aa9ff)); }
.name { fill: var(--signal-fg, #d6dbe4); font-weight: 600; }
.module, .pin-label { fill: var(--signal-muted, #8a93a3); }
.pin { fill: var(--signal-track, #2a2f38); stroke: var(--signal-muted, #8a93a3); vector-effect: non-scaling-stroke; }
/* A pin is coloured as its wires (its shape); filled when a wire reaches it, hollow when nothing does. A parameter left to its value keeps the muted ring. */
.pin.signal { stroke: var(--signal-accent, #4fc3f7); }
.pin.vector { stroke: var(--signal-effective, #ffb74d); }
.pin.events { stroke: var(--signal-meter-rms, #3ecf8e); }
.pin.parameter:not(.connected) { stroke: var(--signal-muted, #8a93a3); }
.pin.signal.connected { fill: var(--signal-accent, #4fc3f7); }
.pin.vector.connected { fill: var(--signal-effective, #ffb74d); }
.pin.events.connected { fill: var(--signal-meter-rms, #3ecf8e); }
/* ADR 0047 phase 4: a pin a plate control's leg reaches, and a die's interface pin it carries on to, in the leg's colour. */
.pin.tone-leg { stroke: var(--signal-effective, #ffb74d); }
/* ADR 0047 phase 5: a connector, a die's parameters' pins in one group on its package's top edge: an outline only (not a pin). */
.connector { fill: color-mix(in srgb, var(--signal-effective, #ffb74d) 12%, transparent); stroke: color-mix(in srgb, var(--signal-effective, #ffb74d) 45%, transparent); stroke-width: 1; vector-effect: non-scaling-stroke; pointer-events: none; }
.connector-label { fill: var(--signal-effective, #ffb74d); font-weight: 600; pointer-events: none; }
.pin.tone-leg.connected { fill: var(--signal-effective, #ffb74d); }
/* ADR 0037 §7: a slot's box (its interface's pins, loaded or not); an empty one hollow, its outline dashed; an unmatched port's pin hollow. */
.slot > .box { stroke: var(--signal-accent, #4fc3f7); stroke-width: 1.5; }
.slot.empty > .box { fill: none; stroke: var(--signal-muted, #8a93a3); stroke-dasharray: 5 3; }
.slot-content { font-style: italic; }
.node > .pin.unmatched { fill: var(--signal-bg, #16181d); stroke-dasharray: 2 2; }
.add-pin { fill: var(--signal-accent, #4fc3f7); font-weight: 700; cursor: pointer; }
/* ADR 0037, editable insides: what a slot's inside shown is (its own, or read-only until the first edit makes it). */
.inside-note { position: absolute; top: 8px; left: 50%; transform: translateX(-50%); max-width: 80%; padding: 4px 10px; font-size: 12px; pointer-events: none; visibility: hidden;
  background: var(--signal-panel, #1f232b); border: 1px solid var(--signal-accent, #4fc3f7); border-radius: var(--signal-radius, 6px); }
.inside-note.read-only { border-color: var(--signal-effective, #ffb74d); }
.inside-note.shown { visibility: visible; }
:host(:not([editing])) .add-pin { display: none; }
.node > .pin.hover { stroke: var(--signal-fg, #d6dbe4); stroke-width: 2.5; }
/* A selected pin: its stroke in the focus colour, and a ring twice its size around it, with a halo. */
.node > .pin.selected { stroke: var(--signal-focus, #5aa9ff); stroke-width: 2; }
.ring { fill: none; stroke: var(--signal-focus, #5aa9ff); stroke-width: 2.5; vector-effect: non-scaling-stroke; pointer-events: none; filter: drop-shadow(0 0 3px var(--signal-focus, #5aa9ff)); }
.wire { fill: none; stroke-width: 1.5; vector-effect: non-scaling-stroke; }
.wire.signal { stroke: var(--signal-accent, #4fc3f7); }
.wire.vector { stroke: var(--signal-effective, #ffb74d); }
.wire.events { stroke: var(--signal-meter-rms, #3ecf8e); }
/* A converter (a rate change): fainter, not dashed (2026-11-02). */
.wire.dashed { opacity: 0.55; }
/* Under the pointer (the hit test's, not :hover, which a thin path hardly takes), or a menu's target. */
.wire.hover { stroke-width: 2.5; }
/* A selected wire, drawn again in its level's overlay above the other wires: thick, over a soft focus-coloured halo. */
.halo { fill: none; stroke: var(--signal-focus, #5aa9ff); stroke-width: 11; stroke-opacity: 0.4; stroke-linecap: round; stroke-linejoin: round; vector-effect: non-scaling-stroke; }
.wire.raised { stroke-width: 4; }
.overlay { pointer-events: none; }
/* Many selected (more than MANY_MARKS): strokes only, no glow, halo or ring, which would cost a filter or two paths each. */
svg.many .selected > .box { filter: none; }
/* An open composite selected: its outline only; its glow would grow with the zoom over its inside. */
.selected.open > .box { filter: none; }
svg.many .wire.selected { stroke-width: 4; }
/* Show in Schematic (2026-10-29): the selection revealed pulses twice; with reduced motion its glow fades once, nothing blinks. */
svg.shown-flash .selected, svg.shown-flash .halo, svg.shown-flash .ring { animation: shown-pulse 0.3s ease-in-out 4 alternate; }
@keyframes shown-pulse { from { opacity: 1; } to { opacity: 0.25; } }
@media (prefers-reduced-motion: reduce) {
  svg.shown-flash .selected, svg.shown-flash .halo, svg.shown-flash .ring { animation: shown-fade 1.2s ease-in 1; }
}
@keyframes shown-fade { from { filter: drop-shadow(0 0 8px var(--signal-focus, #5aa9ff)); } to { filter: none; } }
.level { fill: var(--signal-track, #2a2f38); }
.level-fill { fill: var(--signal-meter-rms, #3ecf8e); }
.level-mark { fill: var(--signal-muted, #8a93a3); visibility: hidden; }
/* 2026-10-25: an instance the fault guard muted (app.muted), or a composite holding one: a dashed red edge and the word. */
.muted > .box { stroke: var(--signal-error, #e5534b); stroke-width: 2; stroke-dasharray: 4 3; }
.muted-mark { fill: var(--signal-error, #e5534b); font-weight: 600; }
[data-state="no-slot"] > .level-mark { visibility: visible; }
[data-state="no-slot"] > .level-fill, [data-state="idle"] > .level-fill, [data-state="pending"] > .level-fill { visibility: hidden; }
/* The toolbar (the owner's, 2026-10-22: "these buttons should sit on a toolbar that belongs to the schematic view"): Edit patch and the breadcrumbs left, Fit and the resets right. */
.bar { flex: none; display: flex; gap: 6px; align-items: center; height: 32px; box-sizing: border-box; padding: 0 8px;
  background: var(--signal-panel, #1f232b); border-bottom: 1px solid var(--signal-knob-edge, #3a414d); }
.bar > button { flex: none; }
/* The breadcrumbs, cut in the middle when they do not fit (\`fitCrumbs\`), never wrapping. */
.crumbs { display: flex; gap: 2px; flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; align-items: center; }
.crumbs > button { flex: none; }
.crumbs > button:last-child { flex: 0 1 auto; min-width: 2em; overflow: hidden; text-overflow: ellipsis; }
.crumbs > .cut { flex: none; padding: 0 2px; color: var(--signal-muted, #8a93a3); }
button { font: inherit; color: inherit; background: var(--signal-knob, #262b34); border: 1px solid var(--signal-knob-edge, #3a414d); border-radius: 4px; padding: 2px 8px; }
.message button { pointer-events: auto; margin-left: 8px; }
.message { position: absolute; left: 8px; bottom: 8px; color: var(--signal-muted, #8a93a3); pointer-events: none; }
svg.stale { opacity: 0.4; filter: grayscale(1); }
.diagnostics { position: absolute; left: 8px; right: 8px; bottom: 28px; max-height: 40%; overflow: hidden; visibility: hidden; padding: 6px 8px;
  white-space: pre-wrap; background: var(--signal-panel, #1f232b); border: 1px solid var(--signal-effective, #ffb74d); border-radius: var(--signal-radius, 6px); }
.diagnostics h3 { margin: 0 0 4px; font-size: 12px; color: var(--signal-effective, #ffb74d); }
.tip { position: absolute; left: 0; top: 0; pointer-events: none; visibility: hidden; white-space: pre; padding: 2px 6px;
  background: var(--signal-knob, #262b34); border: 1px solid var(--signal-knob-edge, #3a414d); border-radius: 4px; }
/* The sidebar (2026-10-17): a fixed column at the left, never over the drawing; its content scrolls inside it. */
/* In the Deck (ADR 0051 §8, the owner's 2026-11-02): no board toolbar and no sidebar of its own; the bar's layers,
   Edit and the context menu stand for them, and Inspect opens the sidebar as a floating panel. */
:host([plane]) { --side-width: 0px; }
:host([plane]) .bar { display: none; }
:host([data-panning]) .stage { cursor: move; }
/* The Deck draws no dashed or dotted line (the owner, 2026-11-02): an empty slot and a muted chip keep their colours, solid. */
:host([plane]) .slot.empty > .box, :host([plane]) .muted > .box { stroke-dasharray: none; }
/* Its cables' corners and ends round, as the Deck's Wiring cables (\`.w-cable\`). */
:host([plane]) .wire { stroke-linejoin: round; stroke-linecap: round; }
:host([plane]) .side { display: none; }
:host([plane][inspecting]) .side { display: flex; left: auto; right: 12px; top: 12px; bottom: auto; width: 300px; max-height: calc(100% - 24px); z-index: 20;
  border: 1px solid var(--signal-knob-edge, #3a414d); border-radius: 8px; box-shadow: 0 8px 24px rgba(0, 0, 0, 0.45); }
.side { position: absolute; left: 0; top: 0; bottom: 0; width: var(--side-width); box-sizing: border-box; display: flex; flex-direction: column;
  background: var(--signal-panel, #1f232b); border-right: 1px solid var(--signal-knob-edge, #3a414d); }
.side-head { flex: none; display: flex; align-items: center; gap: 6px; height: 32px; box-sizing: border-box; padding: 0 4px; border-bottom: 1px solid var(--signal-knob-edge, #3a414d); }
.side-head h2 { flex: 1; min-width: 0; margin: 0; font-size: 11px; font-weight: 600; color: var(--signal-muted, #8a93a3); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.side-head .collapse { flex: none; width: 20px; height: 22px; padding: 0; }
:host([side-collapsed]) .side-head h2, :host([side-collapsed]) .side-body { display: none; }
:host([side-collapsed]) .side-head { border-bottom: none; }
.side-body { flex: 1; min-height: 0; overflow-y: auto; overflow-x: hidden; scrollbar-gutter: stable; padding: 8px; box-sizing: border-box; }
.side h3 { margin: 0; font-size: 12px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.side h4 { margin: 10px 0 4px; font-size: 11px; color: var(--signal-muted, #8a93a3); font-weight: 600; text-transform: uppercase; letter-spacing: 0.04em; }
.side .subtitle { color: var(--signal-muted, #8a93a3); margin-bottom: 6px; }
.side .about { margin: 0 0 6px; padding: 4px 6px; line-height: 1.35; overflow-wrap: anywhere; border-left: 2px solid var(--signal-accent, #4fc3f7); background: var(--signal-track, #2a2f38); border-radius: 0 3px 3px 0; }
.side dl { display: grid; grid-template-columns: 6.5rem 1fr; gap: 2px 8px; margin: 0; }
.side dt { color: var(--signal-muted, #8a93a3); }
.side dd { margin: 0; overflow-wrap: anywhere; }
.side .actions { display: flex; flex-wrap: wrap; gap: 4px; margin: 6px 0; }
.side .actions button:disabled { opacity: 0.45; }
.side .note { color: var(--signal-effective, #ffb74d); margin-top: 4px; }
.side button.link { border: none; background: none; padding: 0; color: var(--signal-accent, #4fc3f7); text-align: left; cursor: pointer; overflow-wrap: anywhere; }
.side button.link:hover { text-decoration: underline; }
.side button.link:disabled { color: var(--signal-muted, #8a93a3); cursor: default; text-decoration: none; }
.side ul { list-style: none; margin: 0; padding: 0; }
.side li { margin: 2px 0; }
.side .pinrow { display: grid; grid-template-columns: 10px 1fr auto; gap: 4px; align-items: baseline; margin-top: 4px; }
.side .pinrow .what { color: var(--signal-muted, #8a93a3); white-space: nowrap; }
.side .dot { width: 8px; height: 8px; border-radius: 50%; box-sizing: border-box; border: 1.5px solid var(--signal-muted, #8a93a3); align-self: center; }
.side .dot.signal { border-color: var(--signal-accent, #4fc3f7); }
.side .dot.vector { border-color: var(--signal-effective, #ffb74d); }
.side .dot.events { border-color: var(--signal-meter-rms, #3ecf8e); }
.side .dot.signal.connected { background: var(--signal-accent, #4fc3f7); }
.side .dot.vector.connected { background: var(--signal-effective, #ffb74d); }
.side .dot.events.connected { background: var(--signal-meter-rms, #3ecf8e); }
.side .wires { margin: 0 0 0 14px; }
.side .wires li { display: grid; grid-template-columns: 1fr auto; gap: 4px; align-items: baseline; }
.side .remove { padding: 0 5px; }
.side .remove:disabled { opacity: 0.45; cursor: default; }
.side .legend { display: grid; grid-template-columns: 28px 1fr; gap: 4px 8px; align-items: center; }
.side .legend svg { position: static; width: 28px; height: 10px; }
.side .meter-row { display: grid; grid-template-columns: 1fr 9ch; gap: 6px; align-items: center; margin-top: 4px; }
.side .meter-track { height: 4px; background: var(--signal-track, #2a2f38); position: relative; overflow: hidden; }
.side .meter-fill { position: absolute; left: 0; top: 0; bottom: 0; width: 100%; transform-origin: left; transform: scaleX(0); background: var(--signal-meter-rms, #3ecf8e); }
.side .meter-state { color: var(--signal-muted, #8a93a3); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
/* A slot's face (2026-10-30, ui/controls/schematic-faces.js): its part as on the panel, in a layer over the drawing; its area tinted below it. */
.faces { position: absolute; inset: 0; overflow: hidden; pointer-events: none; }
.face-back { fill: color-mix(in srgb, var(--signal-accent, #4fc3f7) 7%, var(--signal-bg, #16181d)); stroke: var(--signal-knob-edge, #3a414d); stroke-dasharray: 2 3; vector-effect: non-scaling-stroke; pointer-events: none; }
svg.tracing .face-area { opacity: 0.35; }
/* The marquee: a Shift- or ⌘-drag (Ctrl-drag off a Mac) on the background. */
.marquee { position: absolute; left: 0; top: 0; width: 0; height: 0; visibility: hidden; pointer-events: none; box-sizing: border-box;
  border: 1px dashed var(--signal-focus, #5aa9ff); background: rgba(90, 169, 255, 0.12); }
/* A trace (ADR 0030 §1): its wires and pins stand out, the rest is dimmed; boundary pins carry badges. */
svg.tracing .wire:not(.traced) { opacity: 0.12; }
svg.tracing .wire.traced { stroke-width: 3; }
svg.tracing .node:not(.traced) > :not(.frame) { opacity: 0.35; }
svg.tracing .node.traced > .box { stroke: var(--signal-fg, #d6dbe4); }
svg.tracing .pin:not(.traced) { opacity: 0.4; }
svg.tracing .pin.traced { stroke: var(--signal-fg, #d6dbe4); stroke-width: 2.5; }
/* Around a chip zoomed into (ADR 0047 §8): its level fades as its die comes in (--surround, down to about a fifth), all but its package, the wires at its pins, its bond wires and what is traced. */
.surround .node:not(.open):not(.traced) { opacity: var(--surround, 0.4); }
.surround .wire:not(.crossing):not(.link):not(.traced) { opacity: var(--surround, 0.3); }
.surround > .net-labels, .surround .board-section, .surround .board-section-edge { opacity: var(--surround, 0.4); }
/* A die's interface lies on its package's edges (ADR 0047 §8): no column of its own; and the package's title fades out as its die comes in. */
.node.edge > .box, .node.edge > .frame { display: none; }
.open > .name, .open > .module { opacity: var(--title, 1); }
/* A composite's or a frame's port label, a summary, a bundle's count (M2.13-2; 2026-10-20: in the level's units, scaling with the drawing, ui/lib/schematic-labels.js). */
.labels { pointer-events: none; }
.lbl { fill: var(--signal-muted, #8a93a3); white-space: pre; paint-order: stroke; stroke: var(--signal-bg, #16181d); stroke-linejoin: round; }
.lbl.count { stroke: none; }
.lbl.centre, .lbl.noted, .lbl.traced { fill: var(--signal-fg, #d6dbe4); }
.lbl.count { fill: var(--signal-bg, #16181d); font-weight: 600; }
.lbg { fill: var(--signal-panel, #1f232b); stroke: none; }
.lbg.traced { stroke: var(--signal-focus, #5aa9ff); stroke-width: 1; vector-effect: non-scaling-stroke; }
.lbg.count { fill: var(--signal-muted, #8a93a3); }
/* An open composite's edge crossed (2026-10-20): its box pin to its frame pin, so a path is one drawing. */
.wire.link { stroke-width: 1; opacity: 0.3; pointer-events: none; }
/* Traced (or under a trace): the path crossing the edge stands out. */
.wire.link.traced, svg.tracing .wire.link.traced { opacity: 1; stroke-width: 3; }
.side .trace { margin: 0 0 10px; padding: 6px; border: 1px solid var(--signal-focus, #5aa9ff); border-radius: var(--signal-radius, 6px); }
.side .trace-head { display: flex; align-items: center; gap: 4px; }
.side .trace-head h3 { flex: 1; min-width: 0; }
.side .trace .toggle { display: flex; gap: 2px; margin: 6px 0 2px; }
.side .trace .toggle button[aria-pressed="true"] { background: var(--signal-focus, #5aa9ff); color: var(--signal-bg, #16181d); border-color: var(--signal-focus, #5aa9ff); }
.side .trace .end { display: grid; grid-template-columns: 1fr; margin: 3px 0 3px 4px; }
.side .trace .end .what { color: var(--signal-muted, #8a93a3); overflow-wrap: anywhere; }
.side .trace .tree { margin-left: 10px; }
.side .trace .tree .count { color: var(--signal-muted, #8a93a3); margin-left: 4px; }
.side .trace .tree .role-start { font-weight: 600; }
.side .trace .tree .role-endpoint::after { content: " ●"; color: var(--signal-focus, #5aa9ff); }
/* An open end (M2.13-2): leads nowhere; marked apart from the real ends. */
.side .trace .tree .role-open::after { content: " ○ open end"; color: var(--signal-muted, #8a93a3); font-weight: normal; }
.side .trace .end.open { border-left: 2px dashed var(--signal-muted, #8a93a3); padding-left: 4px; }
.side .trace .end.open .what { font-style: italic; }
.side .trace summary .count { color: var(--signal-muted, #8a93a3); margin-left: 4px; }
.side .trace details > summary { cursor: pointer; }
.row { display: grid; grid-template-columns: 1fr auto auto 1ch; gap: 2px 6px; align-items: center; margin-top: 4px; }
.row .readout { position: relative; font-variant-numeric: tabular-nums; white-space: pre; color: var(--signal-muted, #8a93a3); }
.row input { grid-column: 1 / 4; width: 100%; margin: 0; }
.row .mark { visibility: hidden; color: var(--signal-effective, #ffb74d); }
.row .mark.on { visibility: visible; }
/* A panel control's property (its attribute in ui/main.html): the name, then its field. */
.row.prop { grid-template-columns: 6em 1fr; }
.row.prop input { grid-column: auto; box-sizing: border-box; min-width: 0; font: inherit; color: inherit; background: var(--signal-bg, #16181d); border: 1px solid var(--signal-knob-edge, #3a414d); border-radius: 3px; padding: 1px 4px; }
${ENTRY_CSS}
${BOARD_CSS}
${EDITOR_CSS}
${MENU_CSS}`;
