// <signal-schematic>: the project's signal path as an infinite-zoom SVG
// schematic with clickable parts (M2.9-1, ADR 0026 §2–3,
// docs/ui-controls.md "Schematic"). It draws the `graph` message: the top
// level's instances and connections, laid out (ui/lib/schematic-layout.js)
// with the positions stored in ui/schematic.toml; zooming in on a composite
// chip fades its inside (its die) in, drawn in its package, and zooming out
// fades it out along the same curve (2026-10-31, semantic zoom); a click or a
// double-click travels into it, and Escape or a breadcrumb back out
// (ADR 0047 §8, phase 3; ui/lib/board-zoom.js,
// ui/lib/schematic-scene.js, ui/lib/schematic-open.js). One view
// transform, wheel and pinch zoom about the pointer, the background drags to
// pan, keys + − 0 and the arrows. Clicking selects an instance, a port or a
// wire and shows it in the sidebar; dragging a box moves it, its wires
// following (`schematic.move`).
// M2.9-3: the bar's Edit patch switch edits the patch
// (ui/controls/schematic-editor.js); off, nothing of it takes an input.
// The selected instance's signal inputs, outputs and parameters on screen carry a meter, scaled to each port's range, from scope and parameters streams
// (ui/lib/schematic-levels.js). Nothing is drawn or streamed while hidden or
// switched off, and nothing runs between events: no animation loop.
// M2.9-1b: each drawn level is one group, kept with its elements; a pan or a
// zoom changes only the groups' matrices, and elements are built again, by
// key, only when what is visible changes (ui/lib/schematic-draw.js). A
// project that stops loading (`graph.error`) leaves the last drawing on
// screen, marked stale, under its diagnostics.
// 2026-10-17 (the owner's "a selection is not visible", "every node and
// every cable should have its own context menu"): the selection is marked
// unmistakably without moving anything (a selected wire drawn again, thick,
// over a halo, above its level's other wires), a wire under the pointer is
// drawn thicker, and an instance, a wire, a pin and the background have a
// context menu (ui/lib/schematic-menu.js): Signal.app's, which shows these
// items first, or in a browser this element's own.
// 2026-10-17 (the owner's "a properties window appears in the top right
// corner which sometimes covers things. Better would be a fixed sidebar on
// the left", "it should be possible to select … grouped groups too"): the
// card is a fixed sidebar left of the drawing area (ui/lib/schematic-sidebar.js),
// collapsible, and several parts can be selected at once
// (ui/lib/schematic-select.js): Shift- or ⌘-click, a Shift-drag on the
// background, ⌘A; a group's boxes drag together and Delete removes them all.
// ADR 0030 §1 (the owner's "we can not trace neither visually, nor in the
// side panel where the signal goes and comes from"): Trace signal (the
// context menu, T on the selection) follows a pin's, a wire's or a box's
// connections across composite boundaries (ui/lib/schematic-trace.js); the
// trace is highlighted at every level drawn and the rest dimmed, boundary
// pins' labels say what lies behind them, and the sidebar's Trace section
// lists it by level, each node a link that reveals it. It survives
// entering and leaving composites and a `graph` push; Escape ends it; it
// goes to the next module or through modules (M2.13-2).
// M2.13-2 (ADR 0030 §1, §3; the owner's "on the outside of the composite
// you can't see which of the 20 inputs is what"): composites' and frames'
// pins are labelled (at first at a fixed size; see 2026-10-20 below), grouped where they would collide
// (ui/lib/schematic-labels.js), a frame's pins with where they connect
// outside and a box's, hovered or traced, where they go inside; a pair's
// wires are one bundle at small scale, fanning out as the view zooms in
// (ui/lib/schematic-bundle.js).
// 2026-10-20 (the owner's "everything should zoom nicely", "on the outside
// and on the inside of the composite, the connecting interface should be
// named", "tracing must be able to go through the composite"): every text
// is drawn in its level's units and scales with the view (labels, summaries,
// counts in each level's group; detail by size, too small hidden); an open
// composite's box pins are joined to its frame pins and named outside its
// edge; a boundary pin's sidebar lists its other side, Go inside / outside.
// 2026-10-22 (the owner's "when I zoom in, a composite opens automatically.
// It would be better if it opened on a click, and there were an × in the
// top-right corner to close it"): a click on a closed composite's box opens
// it where it is, the box's point under the pointer kept in its frame; the
// frame's × (and Escape) closes it and what is open inside it, the view
// kept still; zooming and panning open and close nothing.

import { onDefaultConnection } from '../signal-ui.js';
import { graphGeneration, named } from '../lib/opening.js';
import { ENTRY_CSS, ValueEntry } from './entry-field.js';
import { EDITOR_CSS, SchematicEditor } from './schematic-editor.js';
import { ContextMenu, MENU_CSS, menusClaimed } from './context-menu.js';
import { paletteLevel, removeConnection } from '../lib/schematic-patch.js';
import { disconnectOps, schematicMenu } from '../lib/schematic-menu.js';
import { LEGEND, SELECT_HELP, addressesText, sidebar, tooLargeText, traceSection } from '../lib/schematic-sidebar.js';
import { badgeText, behind, parentPath, resolver, splitAddress, startOf, trace, wireKey } from '../lib/schematic-trace.js';
import { moduleInfo, projectKey } from '../lib/schematic-palette.js';
import { allOf, deletePlan, dragGroup, groupControls, has, hitKey, inside, marqueeStarts, moveMessages, reselectAll, toggled, traceTarget, union } from '../lib/schematic-select.js';
import { formatFixed } from '../lib/format.js';
import { HEADER, PARAMS, addPinAt, dragPosition, insideKey, layout, resetInverse } from '../lib/schematic-layout.js';
import { dieSignature, relayout, structureKey } from '../lib/board-memo.js';
import { pinKey, sceneTones } from '../lib/board-tone.js';
import { portNet, wireNet } from '../lib/board-net.js';
import { orthGeometry } from '../lib/board-route.js';
import { cornerAt } from '../lib/board-view.js';
import { insideBanner, insideReason, isPreviewLevel, isSlotInside, levelData, unmatchedReason, voicesBadge } from '../lib/slot.js';
import { DragFollow, ownedLabels } from '../lib/schematic-drag.js';
import { aroundReason, dragAction, drawOrder, editable, editLevel, openFrameHit, pinOne, shownFrame, unpin } from '../lib/schematic-open.js';
import { MAX_DEPTH, boundaryLinks, breadcrumbs, chain, drawnInside, nodeRect, rebase, reroot, risen, scene } from '../lib/schematic-scene.js';
import { bake, bakeHolds, bakedMatrix, bakedPath, bakedPin, bakedPoint, bakedRect, headPath, inBounds, reconcile, sameItems } from '../lib/schematic-draw.js';
import { hitTest, instanceHit, portHit, reselect, wireHit } from '../lib/schematic-hit.js';
import { cardStream, converterText, dragMessage, releaseMessage, resetMessage, rowValues, staleNotice } from '../lib/schematic-inspector.js';
import { LEVEL_RATE, SLOTS, candidates, levelPlan, levelSpan, mutedOf, parameterSpan } from '../lib/schematic-levels.js';
import { isDiscrete, selectOptions, selectValue, valueLabel } from '../lib/value-set.js';
import { IDENTITY, commandView, deckWheelView, fit, focus, matrix, pan, toLocal, toScreen, wheelView, zoomAt } from '../lib/schematic-view.js';
import { ButtonPan, closePageMenu } from './button-pan.js';
import { WheelKinds } from '../lib/wheel.js';
import { keyCommand, keymap, shownKeys, wheelCommand } from '../lib/keys.js';
import { registerWheel, takesWheel } from './keyboard.js';
import { COUNT_UNITS, LABEL_PX, PITCH_PX, READ_PX, frameSides, insideNote, labelOwners, levelCounts, levelLabels, outsideNote, pinText, setMeasure } from '../lib/schematic-labels.js';
import { bundleClick, bundleText, bundleWires, countPlaces, countsShown, fanOf, nearestWire } from '../lib/schematic-bundle.js';
import { collapsedAt, exportFacts, groupAnchors, labelDetail, notesAt, portGroups } from '../lib/schematic-groups.js';
import { CONTROL_HEAD, TYPE_NAMES, controlFraction, controlHit, controlValue, controlValueText, fitText, glyphParts, panelControls } from '../lib/schematic-controls.js';
import { ControlProperties } from './schematic-control-node.js';
import { levelControls, levelFaces } from '../lib/parts.js';
import { FACE_LABEL_CHARS, hotAddresses } from '../lib/schematic-face.js';
import { SchematicFaces } from './schematic-faces.js';
import { BOARD_CSS, SchematicBoard } from './schematic-board.js';
import { HIT_OPACITY, ZOOM_MS, ease, surroundOpacity, tween, zoomInView } from '../lib/board-zoom.js';

/** A module's card radius (layout units), the Deck's Wiring boxes' (ui/controls/plane.js `.w-box`). */
const CARD_RX = 6;
const SVG = 'http://www.w3.org/2000/svg';
/** A press that moves less than this (px) is a click. */
const DRAG_PX = 3;
/** A control-click is a right click on a Mac only. */
const MAC = /Mac/i.test(globalThis.navigator?.userAgentData?.platform ?? globalThis.navigator?.platform ?? '');
/** Text smaller than this on screen (px) is not drawn (READ_PX: every text of the drawing scales with it, 2026-10-20). */
const MIN_TEXT_PX = READ_PX;
/** An open composite's box's pin names are hidden above this text size on screen (px): zoomed into it, its frame inside names the same ports. */
const OUTWARD_MAX_PX = 40;
/** After the view settles (ms), the level streams follow it. */
const SETTLE_MS = 150;
/** Above this many parts selected, each is marked by its stroke alone. */
const MANY_MARKS = 64;
/** Where the sidebar's collapse is kept, per viewer (localStorage). */
const SIDE_KEY = 'signal.schematic.sidebar';
/** An open composite's own pins are at most this radius on screen (px). */
const OPEN_PIN_PX = 4;
/** A view's margin (px) on its other edges. */
const MARGIN_PX = 24;
/** How long Show in Schematic flashes what it revealed (ms): two pulses, with a margin. */
const SHOWN_FLASH_MS = 1300;
/** A composite's inside fitted to the view keeps this far (px) from the left and right edges: room for its frame's labels, outside its pins. */
/** A second click within this long (ms) and DOUBLE_PX of a click that opened or closed a composite is the double-click's, not one of its own. */
const DOUBLE_MS = 500;
const DOUBLE_PX = 6;
/** A die the zoom opens fades in over at least this long (ms), however far past its band's start it opened (2026-10-31). */
const RISE_MS = 200;

const CSS = `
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

function el(name, attributes = {}, text = null) {
  const node = document.createElementNS(SVG, name);
  for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, String(value));
  if (text !== null) node.textContent = text;
  return node;
}

function html(name, properties = {}) {
  return Object.assign(document.createElement(name), properties);
}

/** Where the box a gesture drags goes (`dragPosition`). */
function dragTo(gesture) {
  return dragPosition(gesture.hit.node, { x: gesture.last.x - gesture.start.x, y: gesture.last.y - gesture.start.y }, gesture.k);
}

export class SignalSchematic extends HTMLElement {
  constructor() {
    super();
    this.view = IDENTITY;
    this.viewport = { w: 0, h: 0 };
    this.graph = null;
    /** What each module type is (`moduleInfo` of the last `modules` reply), and of which project; a request in flight. */
    this.modulesKnown = { info: null, project: null, asking: null };
    this.layouts = new Map();
    /** Positions moved here and not yet in a pushed `graph`: level → instance → {x, y}. */
    this.moved = new Map();
    this.open = new Set();
    this.pinned = new Set();
    /** ADR 0047 §8: the view's travel into a chip or out of one (`{from, to, start, done}`), or null. */
    this.zooming = null;
    /** The person zoomed out since the last frame: a die gone below its threshold is left (`leaveFaded`). */
    this.zoomedOut = false;
    /** The person zoomed in since the last frame, about this screen point: a die come over its threshold opens (`openRisen`). */
    this.zoomedIn = null;
    this.drawn = null;
    /** Each drawn level's group and its elements, by path. */
    this.groups = new Map();
    /** The paths of the groups in the SVG, in order. */
    this.order = [];
    this.crumbKey = null;
    /** The elements marked `selected` (a Set) and `hover`. */
    this.marked = { selected: new Set(), hover: null };
    /** The wire under the pointer (a hit), and the target of an open context menu. */
    this.hovered = null;
    this.menuState = null;
    /** The keyboard's menu anchor while its right click is dispatched. */
    this.keyMenu = null;
    /** Each selected wire's copy and halo, in its level's overlay; each selected pin's ring (by the element marked). */
    this.halos = new Map();
    this.rings = new Map();
    /** The host's last word on its scope slots (`scopes`, else `describe`). */
    this.scopes = null;
    this.scopesPushed = false;
    this.fitted = false;
    /** The selection: hits, each part once, the last the one added last (ui/lib/schematic-select.js). */
    this.selected = [];
    this.gesture = null;
    /** The wheel gesture's kind (a mouse, a trackpad, a pinch), kept for the gesture. */
    this.wheelKinds = new WheelKinds();
    this.pending = false;
    this.barsPending = false;
    this.stops = [];
    this.levelSubs = new Map();
    /** Each metered plan port's last span, `{lo, hi, text}`. */
    this.levels = new Map();
    /** Each metered scope port's range (null: the dBFS scale). */
    this.levelRanges = new Map();
    /** The parameters stream of the selected instance's parameters: `{key, stop, addresses}`, or null. */
    this.paramStream = null;
    /** The instances the fault guard muted in the run (`app.mutedInstances`), as a set of addresses. */
    this.mutedSet = new Set();
    this.mutedKey = '';
    this.refused = new Map();
    this.bars = new Map();
    /** A node's element → its level bars, `[[address, {bar, fill, width}]]`. */
    this.barsOf = new WeakMap();
    this.levelTimer = null;
    this.retryTimer = null;
    this.cardValues = new Map();
    this.cardStop = null;
    this.cardRows = [];
    /** The sidebar's live level of a selected pin: `{address, fill, state}`, or null. */
    this.sideMeter = null;
    /** The trace (ADR 0030 §1): `{start, direction, result, badges, version}`, or null. */
    this.tracing = null;
    this.traceVersion = 0;
    /** A boundary pin's one-hop note, by side and address, for the `graph` shown. */
    this.notes = new Map();
    /** The closed composite under the pointer (its address), whose pins show where they go inside. */
    this.hoveredBox = null;
    /** The panel's controls (ui/lib/schematic-controls.js): the panel text read last, its controls, drawn as nodes of the top level. */
    this.panelText = null;
    this.panelControls = [];
    /** Each drawn control's value text, by its node's id: `{text, node}`, written in place. */
    this.controlTexts = new Map();
    /** The sidebar's editor of a selected control's attributes (ui/controls/schematic-control-node.js). */
    this.controlProperties = new ControlProperties(this);
    /** The slots' faces (2026-10-30, ui/controls/schematic-faces.js): their parts drawn as on the panel, over their boxes. */
    this.faces = new SchematicFaces(this);
    /** The pin under the pointer (a hit), which lights the face controls bound to it. */
    this.hoveredPort = null;
    /** ADR 0047 §5–7: the device view, the plate over the board (ui/controls/schematic-board.js). */
    this.board = new SchematicBoard(this);
  }

  /** The part selected last (the context menu's and the keyboard's), or null. */
  get selection() {
    return this.selected.at(-1) ?? null;
  }

  /**
   * The instance whose ports carry meters (2026-10-25: only the selected
   * one): the selected instance, or the instance of a selected pin.
   */
  get metered() {
    const s = this.selection;
    if (s?.kind === 'instance') return s.address;
    if (s?.kind === 'port' && s.node?.kind === 'instance') return `${s.path}/${s.node.name}`;
    return null;
  }

  /** `app.mutedInstances`: the boxes marked muted change only when the list does. */
  mutedSeen(app) {
    const list = Array.isArray(app?.mutedInstances) ? app.mutedInstances : [];
    const key = list.join('\t');
    if (key === this.mutedKey) return;
    this.mutedKey = key;
    this.mutedSet = new Set(list);
  }

  connectedCallback() {
    if (!this.shadowRoot) this.build();
    this.resize = new ResizeObserver(() => this.measure());
    this.resize.observe(this);
    this.resize.observe(this.stage);
    this.onVisibility = () => this.activity();
    document.addEventListener('visibilitychange', this.onVisibility);
    this.stopDefault = onDefaultConnection((connection) => this.attach(connection));
    this.menuCloser = (event) => {
      if (this.menu.isOpen && !event.composedPath().includes(this.menu.list)) this.menu.close();
    };
    this.menuBlur = () => this.menu.close();
    window.addEventListener('pointerdown', this.menuCloser, true);
    window.addEventListener('blur', this.menuBlur);
  }

  disconnectedCallback() {
    this.resize?.disconnect();
    document.removeEventListener('visibilitychange', this.onVisibility);
    this.stopDefault?.();
    window.removeEventListener('pointerdown', this.menuCloser, true);
    window.removeEventListener('blur', this.menuBlur);
    this.menu.close();
    this.detach();
  }

  build() {
    const root = this.attachShadow({ mode: 'open' });
    this.tabIndex = 0;
    const style = html('style', { textContent: CSS });
    this.stage = html('div', { className: 'stage' });
    this.svg = el('svg', { role: 'img', 'aria-label': 'Signal schematic' });
    this.bar = html('div', { className: 'bar' });
    this.crumbs = html('nav', { className: 'crumbs' });
    const fitButton = html('button', { type: 'button', textContent: 'Fit', title: 'Fit (0)' });
    fitButton.addEventListener('click', () => this.fitTop());
    const reset = html('button', { type: 'button', textContent: 'Reset layout', title: 'Forget the moved positions of the level shown' });
    reset.addEventListener('click', () => this.resetLayout(this.currentLevel()));
    const resetAll = html('button', { type: 'button', textContent: 'Reset all', title: 'Forget every moved position (removes ui/schematic.toml)' });
    resetAll.addEventListener('click', () => this.resetLayout(null));
    this.bar.append(this.crumbs, fitButton, reset, resetAll);
    this.board.build(this.bar, fitButton);
    this.message = html('div', { className: 'message' });
    this.staleBox = html('section', { className: 'diagnostics' });
    this.tip = html('div', { className: 'tip' });
    this.marquee = html('div', { className: 'marquee' });
    // ADR 0037, editable insides: a slot's inside shown says whose it is, or that an edit makes it the slot's own.
    this.insideNote = html('div', { className: 'inside-note', role: 'status' });
    this.stage.append(this.svg, this.faces.layer, this.message, this.staleBox, this.tip, this.marquee, this.insideNote);
    const main = html('div', { className: 'main' });
    main.append(this.bar, this.stage);
    root.append(style, this.buildSide(), main);
    this.editor = new SchematicEditor(this);
    this.editor.build(this.bar, this.stage);
    this.svg.addEventListener('pointerdown', (e) => this.pointerDown(e));
    this.svg.addEventListener('pointermove', (e) => this.pointerMove(e));
    this.svg.addEventListener('pointerup', (e) => this.pointerUp(e));
    this.svg.addEventListener('pointercancel', () => this.cancelGesture());
    // Capture lost mid-gesture (not the release, which ends it first): let go, as cancelled.
    this.svg.addEventListener('lostpointercapture', (e) => {
      if (this.gesture && e.pointerId === this.gesture.pointer) this.cancelGesture();
    });
    this.svg.addEventListener('pointerleave', () => {
      this.hoveredPort = null;
      this.hideTip();
      this.hoverWire(null);
      this.hoverBox(null);
    });
    this.svg.addEventListener('dblclick', (e) => this.doubleClick(e));
    this.svg.addEventListener('wheel', (e) => this.wheel(e), { passive: false });
    // On the Deck (`plane`, ADR 0051's amendment of 2026-11-02) the wheel is the board's over all of its stage, a face's
    // knob or fader too, and the right or the middle button held pans; the standalone schematic keeps its own.
    this.stage.addEventListener('wheel', (e) => this.deckWheel(e), { passive: false, capture: true });
    this.buttonPan = new ButtonPan(this, {
      capture: this.stage,
      pan: (dx, dy) => {
        this.stopZoom();
        this.setView(pan(this.view, dx, dy));
      },
      doubleRight: () => this.dispatchEvent(new CustomEvent('signal-zoom-lock', { bubbles: true, composed: true })),
      closeMenu: () => {
        closePageMenu(this.ownerDocument);
        this.closeMenu();
      },
      skip: (event) => !this.onDeck() || this.editor.holds(event),
    });
    this.stage.addEventListener('pointerdown', (e) => {
      if (this.buttonPan.down(e)) this.closeMenu();
    }, true);
    this.stage.addEventListener('pointermove', (e) => this.buttonPan.move(e), true);
    this.stage.addEventListener('pointerup', (e) => this.buttonPan.up(e), true);
    this.stage.addEventListener('pointercancel', (e) => this.buttonPan.up(e), true);
    this.stage.addEventListener('lostpointercapture', (e) => this.buttonPan.lost(e));
    // The Add module browser's panes scroll with the wheel: they are not the drawing's.
    registerWheel(this, (event) => event.composedPath().includes(this.stage) && !this.editor.holds(event));
    // Safari's pinch.
    // On the Deck over the whole stage (a face's control too, as the wheel), else over the drawing.
    this.svg.addEventListener('gesturestart', (e) => this.onDeck() || this.pinch(e, true));
    this.svg.addEventListener('gesturechange', (e) => this.onDeck() || this.pinch(e, false));
    this.stage.addEventListener('gesturestart', (e) => this.onDeck() && this.pinch(e, true), true);
    this.stage.addEventListener('gesturechange', (e) => this.onDeck() && this.pinch(e, false), true);
    this.addEventListener('keydown', (e) => this.key(e));
    // Its own context menu, where no page menu took the right click (in a browser).
    this.menu = new ContextMenu({ label: 'Schematic' });
    root.append(this.menu.list);
    this.addEventListener('contextmenu', (e) => this.ownMenu(e));
  }

  // The connection.

  attach(connection) {
    this.detach();
    this.connection = connection;
    if (!connection) return;
    const on = (event, fn) => {
      const stop = connection.on(event, fn);
      if (typeof stop === 'function') this.stops.push(stop);
    };
    on('graph', (graph) => this.setGraph(graph));
    on('graph.error', (error) => this.stale(error));
    on('scopes', (scopes) => this.scopesSeen(scopes, true));
    on('welcome', () => {
      this.faces?.reconnected();
      this.fetch();
    });
    on('describe', () => this.described());
    on('panel.written', (message) => {
      if ((message?.file ?? 'main.html') === 'main.html' && typeof message.html === 'string') this.panelSeen(message.html);
      // A slot's part written (Edit layout, Group into slot): its faces show it at once; the main panel, the plate (ADR 0047 §5).
      this.faces?.written(message);
    });
    on('unsaved', () => this.refreshCard());
    on('app', (app) => {
      this.mutedSeen(app);
      this.activity();
    });
    if (connection.status === undefined || connection.status === 'open') this.fetch();
  }

  detach() {
    for (const stop of this.stops.splice(0)) stop();
    this.releaseLevels();
    this.stopCardStream();
    this.connection = null;
  }

  fetch() {
    this.connection?.request?.({ type: 'graph' }).then(
      (graph) => this.setGraph(graph),
      (error) => {
        if (error.code === 'does-not-load') this.stale(error.reply ?? error);
        else this.say(error.code === 'closed' ? '' : `No schematic: ${error.message}`);
      },
    );
  }

  /** `graph.error`: the last drawing stays, marked stale, under the diagnostics. */
  stale(error) {
    // Another project's error: its drawing is not this one's, so it goes.
    if (this.graph && 'folder' in error && error.folder !== this.graph.folder) {
      this.resetProject();
      this.graph = null;
      this.svg.replaceChildren();
      this.crumbs.replaceChildren();
      this.showSide();
    }
    const notice = staleNotice(error, Boolean(this.graph));
    const title = html('h3', { textContent: notice.title });
    this.staleBox.replaceChildren(title, document.createTextNode(notice.text));
    this.staleBox.style.visibility = 'visible';
    this.svg.classList.toggle('stale', Boolean(this.graph));
  }

  setGraph(graph) {
    this.staleBox.style.visibility = 'hidden';
    this.svg.classList.remove('stale');
    // Another project (its `projectId`, never its name: two projects may share one): nothing of the last one's view is kept.
    if (this.graph && projectKey(graph) !== projectKey(this.graph)) this.resetProject();
    const old = new Map(this.layouts);
    // The panel's controls follow the project's panel file (read with every graph: a hand edit of it shows).
    this.readPanel();
    this.graph = graph;
    this.notes = new Map();
    this.noteResolver = resolver(graph);
    this.editor.graphSeen(graph);
    this.layouts.clear();
    this.dieOrders?.clear();
    // A move the graph holds, or written, goes; one still being written (a
    // group's later message) stays, so no box jumps back meanwhile.
    for (const [level, names] of this.moved) {
      const stored = graph.layout?.positions?.[level] ?? {};
      for (const [name, at] of names) if (!at.pending || (stored[name]?.x === at.x && stored[name]?.y === at.y)) names.delete(name);
      if (!names.size) this.moved.delete(level);
    }
    // What did not move stays where it is on screen.
    if (old.size) this.view = rebase(this.view, (level) => old.get(level) ?? null, (level) => this.layoutOf(level));
    this.say(graph.layout?.error ? `Positions ignored: ${graph.layout.error}` : '');
    // The selection is found again in the new graph; what went is let go.
    this.selected = reselectAll(this.selected, (level) => this.layoutOf(level));
    // So is the trace, computed again on the new structure.
    if (this.tracing) this.retrace();
    // So is an open menu's target; a menu whose target went closes.
    const target = this.menuState?.target;
    if (target && target.hit.kind !== 'background') {
      const again = reselect(target.hit, (level) => this.layoutOf(level));
      if (again) target.hit = again;
      else this.closeMenu();
    }
    this.showSide();
    this.schedule();
  }

  /**
   * Another project shown (review 2026-10-31: keyed by `graph.projectId`,
   * `projectKey`): its own view, fitted again, nothing open, selected,
   * traced or being moved; no layout, board memo, face or plate geometry of
   * the last project kept; and a reply the last project's requests get
   * late (a panel read, a part read, a move written) is ignored
   * (`projectGen`).
   */
  resetProject() {
    this.projectGen = (this.projectGen ?? 0) + 1;
    this.stopZoom();
    this.moved.clear();
    this.open = new Set();
    this.pinned = new Set();
    this.fitted = false;
    this.selected = [];
    this.view = IDENTITY;
    this.tracing = null;
    this.closeMenu();
    this.hovered = null;
    this.hoveredBox = null;
    this.hoveredPort = null;
    this.layouts.clear();
    this.lastLaid?.clear();
    this.dieOrders?.clear();
    this.crumbKey = null;
    this.panelText = null;
    this.panelControls = [];
    this.faces?.clear();
    this.board?.resetPlate();
  }

  /**
   * The project's panel file read again (`panel.read` of `main.html`): its
   * controls drawn as nodes of the top level. A project without one (the
   * generated panel) has none; a refused read leaves what is drawn; a read
   * of a project no longer shown is ignored.
   */
  readPanel() {
    const request = this.connection?.request?.({ type: 'panel.read', file: 'main.html' });
    const gen = this.projectGen ?? 0;
    request?.then(
      (read) => {
        if (gen !== (this.projectGen ?? 0)) return;
        // Its style sheets style the slots' faces as they style the panel.
        this.faces?.pageSeen(read?.exists ? (read.text ?? '') : '');
        this.panelSeen(read?.exists ? (read.html ?? read.text ?? '') : '');
      },
      () => {},
    );
  }

  /** Panel text `text` (a file's `<signal-panel>` content): its controls, the top level laid out again when they changed. */
  panelSeen(text) {
    if (text === this.panelText) return;
    this.panelText = text;
    this.panelControls = panelControls(text);
    // No panel file: no plate, nothing of one measured before.
    if (!text) this.board?.resetPlate();
    // ADR 0047 §5: the vias are these controls on the plate drawn.
    this.board?.remeasure();
    if (!this.graph) return;
    this.layouts.delete('');
    this.selected = reselectAll(this.selected, (level) => this.layoutOf(level));
    this.showSide();
    this.schedule();
  }

  /**
   * The host's free scope slots: a `scopes` push (`pushed`), or `describe`
   * until the first push. Kept with when it came and the slots held then.
   */
  scopesSeen(scopes, pushed) {
    if (!pushed && this.scopesPushed) return;
    if (typeof scopes?.free !== 'number') return;
    this.scopesPushed ||= pushed;
    this.scopes = { free: scopes.free, sinceFreedMs: scopes.sinceFreedMs ?? null, at: performance.now(), held: this.levelSubs.size };
    if (pushed) this.updateLevels();
  }

  described() {
    this.scopesSeen(this.connection?.description?.scopes, false);
    this.activity();
    // The sidebar is built again only when its rows change (a `describe`
    // that arrives after the selection, or another structure); values in place.
    const model = this.sideModel();
    const rows = (m) => (m?.parameters ?? []).map((r) => `${r.address} ${r.editable}`).join('\n');
    if (rows(model) !== rows(this.cardModel)) this.showSide();
    else this.refreshCard();
  }

  say(text) {
    this.message.textContent = text;
  }

  // What is shown.

  /** Streams flow only while shown, switched on and playing. */
  get active() {
    const c = this.connection;
    return Boolean(this.viewport.w > 0 && document.visibilityState !== 'hidden' && c && c.streaming !== false && c.description?.playing);
  }

  activity() {
    this.updateLevels();
    this.updateCardStream();
    if (this.viewport.w > 0) this.schedule();
  }

  /** The drawing area (right of the sidebar): what the view, Fit and every screen coordinate are of. */
  measure() {
    const rect = this.stage.getBoundingClientRect();
    this.viewport = { w: rect.width, h: rect.height };
    if (this.crumbs.children.length) this.fitCrumbs();
    // A hidden tab is 0×0: nothing to draw, nothing to stream.
    this.activity();
  }

  layoutOf(level) {
    if (!this.graph) return null;
    // A die's parameters follow its package's pins (`dieFor`): the level around is laid out first.
    if (level !== '' && !this.layouts.has('') && !this.layouts.has(level) && !this.layingTop) this.layoutOf('');
    if (!this.layouts.has(level)) {
      if (level === '') this.layingTop = true;
      try {
        this.layLevel(level);
      } finally {
        if (level === '') this.layingTop = false;
      }
    }
    return this.layouts.get(level) ?? null;
  }

  /**
   * Level `level` laid out into the cache (`layoutOf`). ADR 0047 phase 4:
   * a board level whose structure, options and dies are as when it was last
   * laid out keeps that very layout (a value, the selection, a meter change
   * nothing), and one in which only some instances moved reroutes only
   * their wires (`relayout`, ui/lib/board-memo.js); else a full layout.
   */
  layLevel(level) {
    {
      // ADR 0037, editable insides: a slot's read-only inside (`graph.insides`) too.
      const source = levelData(this.graph, level);
      if (!source) return null;
      const stored = { ...(this.graph.layout?.positions?.[level] ?? {}), ...Object.fromEntries([...(this.moved.get(level) ?? [])].map(([name, at]) => [name, { x: at.x, y: at.y }])) };
      const order = level === '' ? null : (this.dieOrders?.get(level) ?? null);
      const key = `${this.layoutEpoch ?? 0}\n${level === '' ? (this.board?.plate?.key ?? '') : JSON.stringify(order ? [...order] : null)}\n${this.panelText ?? ''}\n${structureKey(source)}`;
      this.lastLaid ??= new Map();
      const prev = this.lastLaid.get(level) ?? null;
      // Kept as it was, the top level's packages still order their dies' parameters (`dieFor` asks only on a full layout).
      if (level === '' && prev?.key === key && prev.orders) {
        this.dieOrders ??= new Map();
        for (const [l, order] of prev.orders) if (!this.dieOrders.has(l)) this.dieOrders.set(l, order);
      }
      // The dies this level is laid around, recorded as it asks for them (`dieFor`).
      const outer = this.diesAsked;
      const dies = new Map();
      this.diesAsked = dies;
      let result;
      try {
        result = relayout(prev, key, stored, () => this.fullLayout(level, source, stored), (was) => [...(was ?? [])].every(([l, sig]) => dieSignature(this.layoutOf(l)) === sig));
      } finally {
        this.diesAsked = outer;
      }
      this.layoutsHow = result.how;
      const orders = level === '' ? (result.how === 'full' ? new Map(this.dieOrders ?? []) : prev.orders) : null;
      this.lastLaid.set(level, { key, stored, layout: result.layout, dies: result.how === 'full' ? dies : prev.dies, orders });
      this.layouts.set(level, result.layout);
    }
  }

  /** Level `level`'s full layout from `source` and its `stored` positions. */
  fullLayout(level, source, stored) {
    // M2.13-2: a composite's box lays its pins out in groups (ui/lib/schematic-groups.js).
    // ADR 0046 §6: the main panel's controls at the top level, each slot's part's in its box or its frame.
    // 2026-10-30: a slot with a part shows it as its face, in its box or at its open frame's top, at the size measured.
    return layout(source, stored, {
      factsOf: (module) => exportFacts(module === '' ? null : levelData(this.graph, module)),
      controls: levelControls(this.graph, level, this.panelControls),
      faces: levelFaces(this.graph, level),
      faceSize: this.faces ? (face) => this.faces.sizeOf(face) : null,
      // ADR 0047 §5–6: the top level is the board under the plate; §7–8 (phase 3): every inside is a die, a board
      // of its own at its natural size, scaled into its package, which takes its shape and pins (`dieFor`).
      board: { ...(level === '' ? (this.board?.option() ?? {}) : { die: true, paramOrder: this.dieOrders?.get(level) ?? null }), dieOf: (node) => this.dieFor(node) },
    });
  }

  /**
   * The die of package `node` (ADR 0047 §7–8): its inside laid out, once,
   * its parameters' strip in the order of the package's top pins (its vias'
   * order) when the package asks first; null without an inside here.
   */
  dieFor(node) {
    const level = insideKey(node);
    if (!levelData(this.graph, level)) return null;
    this.dieOrders ??= new Map();
    if (!this.layouts.has(level) && node.topOrder && !this.dieOrders.has(level)) this.dieOrders.set(level, node.topOrder);
    const die = this.layoutOf(level);
    this.diesAsked?.set(level, dieSignature(die));
    return die;
  }

  rootBounds() {
    return this.layoutOf('')?.bounds ?? { x: 0, y: 0, w: 1, h: 1 };
  }

  /** The whole top level in view on the stage (its composites are closed by Fit itself, `fitTop`). */
  fitAll() {
    return fit(this.rootBounds(), this.viewport, MARGIN_PX);
  }

  /** Fit, 0 and the top breadcrumb: every composite closed, the whole top level in view (M2.13-3). */
  fitTop() {
    this.stopZoom();
    this.pinned = new Set();
    this.setView(this.fitAll());
  }

  /** The view set (a zoom, a pan, Enter, a breadcrumb, Fit): it only moves the view, opening and closing nothing (2026-10-22). */
  setView(view) {
    // The person's (or a command's) view stops a travel where it is.
    this.stopZoom();
    this.view = view;
    this.schedule();
  }

  /** One redraw at the next frame, only when something changed. */
  schedule() {
    if (this.pending || this.viewport.w === 0) return;
    this.pending = true;
    requestAnimationFrame(() => {
      this.pending = false;
      this.render();
    });
  }

  render() {
    if (!this.graph || this.viewport.w === 0) return;
    this.renderCount = (this.renderCount ?? 0) + 1;
    if (!this.fitted) {
      this.view = this.fitAll();
      this.fitted = true;
    }
    const layoutOf = (level) => this.layoutOf(level);
    // Only what the person zoomed into is open (`pinned`; ADR 0047 §8: its die drawn in its package, nothing moved).
    this.drawn = scene({ layoutOf, view: this.view, viewport: this.viewport, pinned: this.pinned });
    // Zoomed out past a die's threshold (ADR 0047 §8): its level is left, as Escape leaves it.
    if (this.leaveFaded()) this.drawn = scene({ layoutOf, view: this.view, viewport: this.viewport, pinned: this.pinned });
    // Zoomed in over one (2026-10-31, semantic zoom): it opens, fading in from where zooming out leaves it.
    this.openRisen();
    this.applyRise();
    // ADR 0047 phase 4: one colour per net, carried into each die through its package's pins.
    sceneTones(this.drawn.levels);
    // Kept in the coordinates of the deepest level under the centre.
    this.view = this.drawn.view;
    this.open = this.drawn.open;
    // A level with nothing on screen is not drawn, nor a parent of which
    // only open boxes' insides show (the background's colour).
    // An open composite's inside is drawn even with nothing of it on screen: the links across its edge lead into it (2026-10-20).
    const shown = this.drawn.levels.filter((level) => (level.nodes.length || level.wires.length || level.parent) && !level.behind);
    let changed = false;
    const paths = [];
    for (const level of shown) {
      const drew = this.drawLevel(level);
      if (drew === null) continue;
      paths.push(level.path);
      changed = drew || changed;
    }
    for (const path of this.groups.keys()) {
      if (!paths.includes(path)) {
        this.groups.delete(path);
        changed = true;
      }
    }
    // Only when levels open or close: a pan or a zoom changes matrices.
    if (!sameItems(paths, this.order)) {
      this.svg.replaceChildren(...paths.map((path) => this.groups.get(path).g));
      this.order = paths;
    }
    if (changed) this.collectBars();
    this.applyDepth();
    this.applyMarks();
    this.applyTrace();
    this.applyDrag();
    this.faces?.sync(this.drawn);
    this.board?.showMeasures(this.layoutOf(''));
    this.drawCrumbs();
    // A selected composite opened or closed (a click, its ×, the sidebar's
    // own Open in place or Close): its buttons follow.
    if (this.sideStateKey() !== this.sideShownKey) this.showSide();
    this.applyBars();
    clearTimeout(this.levelTimer);
    this.levelTimer = setTimeout(() => this.updateLevels(), SETTLE_MS);
  }

  /**
   * Level `level` (a scene entry) in its group: its matrix always, its
   * elements only when what it shows changed. Returns whether they did, or
   * null for a level its coordinates cannot place on screen (past the
   * camera's precision), which is not drawn: never a matrix out of bounds.
   */
  drawLevel(level) {
    let drawn = this.groups.get(level.path);
    if (!drawn) {
      const wires = el('g');
      const overlay = el('g', { class: 'overlay' });
      const nodes = el('g');
      // An open composite's edge crossed (its box's pins to its frame's), and the level's labels in its own units (2026-10-20).
      const links = el('g');
      const labels = el('g', { class: 'labels' });
      // A slot's inside opened: the slot's face at its top (2026-10-30), its area drawn here.
      const face = el('g');
      // ADR 0047 §5–6: the plate's area under the board, its cards' ghosts over it (X-ray), the nets drawn as labels.
      const plate = el('g', { class: 'plate-layer' });
      const ghosts = el('g', { class: 'plate-layer plate-ghosts' });
      const nets = el('g', { class: 'net-labels' });
      // ADR 0047 phase 4: the ribbons' bands, under the wires (each member drawn over its band, its way through it visible).
      const ribbons = el('g', { class: 'ribbons' });
      drawn = { g: el('g'), plate, ghosts, ribbons, wires, links, overlay, face, nodes, labels, nets, baked: null, wireCache: new Map(), nodeCache: new Map(), bundleCache: new Map(), shown: null, labelKey: null, sizes: [] };
      drawn.g.append(plate, ribbons, wires, links, overlay, drawn.face, nodes, ghosts, labels, nets);
      this.groups.set(level.path, drawn);
    }
    const transform = level.transform;
    if (!drawn.baked || drawn.layout !== level.layout || !bakeHolds(drawn.baked, transform, this.viewport)) {
      if (drawn.layout !== level.layout) drawn.bundleCache = new Map();
      drawn.baked = bake(transform, this.viewport);
      drawn.layout = level.layout;
      drawn.wireCache = new Map();
      drawn.nodeCache = new Map();
      drawn.shown = null;
    }
    const placed = bakedMatrix(drawn.baked, transform);
    if (!drawn.baked.representable || !inBounds(placed)) return null;
    const text = (px) => px * transform.k >= MIN_TEXT_PX;
    const open = level.nodes.filter((n) => n.composite && this.drawn.open.has(`${level.path}/${n.name}`)).map((n) => n.name).join('/');
    // An open composite's own pins keep about their size on screen (in half-octave steps of the scale): never huge discs over its frame.
    level.pinK = open ? 2 ** (Math.floor(Math.log2(transform.k) * 2) / 2) : 1;
    level.openKey = open;
    // The box around this level's inside, when it is open in place: its pins are joined to the frame's (its groups collapsed or not).
    const parentCollapsed = Boolean(level.parent?.collapsed);
    // ADR 0047 phase 4: a board's corners are rounded to CORNER_PX on screen (in half-octave steps of the scale), its tones its nets'.
    level.corner = level.layout.board ? cornerAt(transform.k) : null;
    const sizes = `${text(12)} ${text(9)}${open ? ` ${level.pinK}` : ''} ${parentCollapsed} ${this.board?.key ?? ''} ${level.corner ?? ''} ${level.toneKey ?? ''}`;
    // M2.13-2: a pair's wires bundled at small scale (ui/lib/schematic-bundle.js), the traced and selected ones on their own above.
    const solo = this.soloWires(level);
    // A level a box of which is dragged: every wire on its own, as DragFollow moves them by id.
    const dragging = this.levelDragged(level);
    // On the board (ADR 0047, the owner's verdict) zoom decides nothing drawn: every wire on its own, every pin.
    const steady = Boolean(level.layout.board);
    const fan = dragging || steady ? 1 : fanOf(transform.k);
    // Small, a composite's port groups are one pin each, its wires joining it (not while a box of the level is dragged).
    const collapsed = !dragging && !steady && collapsedAt(transform.k);
    level.collapsed = collapsed;
    const soloKey = [...solo].join('\t');
    // ADR 0047 §6: a hidden kind's wires are not drawn; a labelled net traced or selected is drawn whole.
    const levelWires = this.board?.wires(level, solo, (w) => wireKey(w.written)) ?? level.wires;
    const shown = drawn.shown;
    const same =
      shown &&
      shown.sizes === sizes &&
      shown.open === open &&
      shown.fan === fan &&
      shown.collapsed === collapsed &&
      shown.solo === soloKey &&
      shown.metered === this.metered &&
      shown.mutedKey === this.mutedKey &&
      sameItems(shown.nodes, level.nodes) &&
      sameItems(shown.wires, levelWires);
    if (same) level.bundles = shown.items;
    else {
      const baked = drawn.baked;
      const ends = collapsed ? this.groupEnds(level.layout) : null;
      const items = bundleWires(levelWires, transform.k, { solo, bottom: level.layout.bottom, cache: drawn.bundleCache, fanned: dragging || steady, ends, avoid: level.layout.avoid ?? null });
      level.bundles = items;
      const wires = reconcile(
        drawn.wireCache,
        items,
        (w) => (w.kind === 'bundle' ? `bundle ${w.key}` : w.id),
        () => '',
        (w) => (w.kind === 'bundle' ? this.bundleElement(level, w, baked) : this.wireElement(level, w, baked)),
      );
      // An open composite's frame last, over the neighbours it grew over (M2.13-3; hit testing takes it there first).
      const nodes = reconcile(
        drawn.nodeCache,
        drawOrder(level.nodes, level.layout.opened),
        (n) => n.id,
        (n) => {
          const address = `${level.path}/${n.name}`;
          return `${this.drawn.open.has(address)} ${sizes} ${collapsed} ${this.metered === address} ${mutedOf(this.mutedSet, address)}`;
        },
        (n) => this.nodeElement(level, n, baked, text, collapsed),
      );
      if (!sameItems([...drawn.wires.children], wires.elements)) drawn.wires.replaceChildren(...wires.elements);
      drawn.links.replaceChildren(...this.linkElements(level, baked));
      drawn.face.replaceChildren(...(level.layout.face ? [this.faceArea(baked, level.layout.face, `${level.path}#frame`, { path: level.path, root: level.path })] : []));
      if (level.layout.board && level.path === '') {
        this.board?.drawPlate(drawn.plate, drawn.ghosts, baked, bakedRect, bakedPoint, (...a) => this.faceArea(...a), text, level.layout);
        drawn.nets.replaceChildren();
        this.board?.drawRibbons(drawn.ribbons, drawn.nets, level, baked, bakedRect, bakedPoint, text);
      } else {
        drawn.plate.replaceChildren();
        drawn.ghosts.replaceChildren();
        // A die's own net labels, and the stubs at its edge pins naming what enters and leaves there (ADR 0047 §8).
        if (level.layout.board) {
          drawn.nets.replaceChildren();
          this.board?.drawRibbons(drawn.ribbons, drawn.nets, level, baked, bakedRect, bakedPoint, text);
        } else {
          drawn.nets.replaceChildren();
          drawn.ribbons.replaceChildren();
        }
      }
      if (!sameItems([...drawn.nodes.children], nodes.elements)) drawn.nodes.replaceChildren(...nodes.elements);
      drawn.wireCache = wires.cache;
      drawn.nodeCache = nodes.cache;
      drawn.shown = { sizes, open, fan, collapsed, solo: soloKey, metered: this.metered, mutedKey: this.mutedKey, items, nodes: level.nodes, wires: levelWires };
    }
    drawn.placed = placed;
    drawn.g.setAttribute('transform', matrix(placed));
    // Around an open composite's frame the level is dimmed (M2.13-3): its other boxes and wires, not the frame or the wires crossing into it.
    const surround = Boolean(level.layout.opened);
    if (drawn.surround !== surround) {
      drawn.surround = surround;
      drawn.g.setAttribute('class', surround ? 'surround' : '');
    }
    return !same;
  }

  /** The class of `wire`'s tone at `level` (ADR 0047 phase 4): its net's colour, a die's interface wire its package pin's. */
  toneClass(level, wire) {
    const tone = level.tones?.get(wire.id) ?? (wire.kind === 'binding' ? 'binding' : wire.shape);
    return tone === 'binding' && wire.kind !== 'binding' ? 'tone-leg' : tone;
  }

  /** `wire`'s geometry at `level`: a board's with its corners rounded to CORNER_PX on screen (`level.corner`). */
  wireShape(level, wire) {
    if (!wire.orth || !level.corner) return wire;
    // A wire drawn in a lane or a ribbon turns square: lanes a unit or three apart would cross each other's rounded turns.
    return orthGeometry(wire.display ?? wire.corners, wire.display ? 0 : level.corner);
  }

  wireElement(level, wire, baked) {
    const from = `${level.path}/${String(wire.written.from).replace(/^\//, '')}`;
    const shape = this.wireShape(level, wire);
    return el('path', {
      class: ['wire', this.toneClass(level, wire), wire.dashed ? 'dashed' : '', wire.crossing ? 'crossing' : '', wire.kind === 'binding' ? 'binding' : ''].filter(Boolean).join(' '),
      d: bakedPath(baked, shape.points, shape.curve),
      'data-address': from,
      'data-label': wire.label,
      'data-part': 'schematic',
    });
  }

  /** A bundle (M2.13-2): one thick path of its pair while folded, else its wires fanning out; its count is with the level's labels (drawLabels). */
  bundleElement(level, bundle, baked) {
    const shape = bundle.wires[0].shape;
    const group = el('g', { class: 'bundle', 'data-label': bundle.wires.map((w) => w.label).join('\n'), 'data-part': 'schematic' });
    if (!bundle.members.length) {
      const binding = bundle.wires.every((w) => w.kind === 'binding') ? ' binding' : '';
      const path = el('path', { class: `wire ${shape}${binding}`, d: bakedPath(baked, bundle.points, bundle.curve) });
      path.style.strokeWidth = `${1.5 + Math.log2(bundle.count)}px`;
      group.append(path);
    }
    for (const m of bundle.members) {
      const shape = m.wire.orth && level.corner ? this.wireShape(level, m.wire) : m;
      group.append(el('path', { class: ['wire', this.toneClass(level, m.wire), m.wire.dashed ? 'dashed' : '', m.wire.kind === 'binding' ? 'binding' : ''].join(' ').trim(), d: bakedPath(baked, shape.points, shape.curve) }));
    }
    return group;
  }

  /** Whether a box of `level` (a scene entry) is being dragged: its wires each on their own, its groups open. */
  levelDragged(level) {
    return Boolean(this.gesture?.follow && this.gesture.moved && this.gesture.hit.level === level.level);
  }

  /**
   * The ends of `layout`'s wires to and from a collapsed port group (M2.13-2,
   * ui/lib/schematic-groups.js): its pin, and the group's key, for
   * `bundleWires`; null for a wire with neither end in a group of several.
   */
  groupEnds(layout) {
    let ends = this.groupEndsOf?.get(layout);
    if (ends) return ends;
    const anchors = new Map(layout.nodes.filter((n) => n.groups).map((n) => [n.id, groupAnchors(n)]));
    ends = (w) => {
      const a = anchors.get(w.from.node)?.get(w.from.port);
      const b = anchors.get(w.to.node)?.get(w.to.port);
      if (!a && !b) return null;
      return { a: a ? { x: a.x, y: a.y } : (w.ends?.a ?? w.curve.start), b: b ? { x: b.x, y: b.y } : (w.ends?.b ?? w.curve.segs.at(-1).to), key: `${a?.group.key ?? ''}|${b?.group.key ?? ''}` };
    };
    this.groupEndsOf ??= new WeakMap();
    this.groupEndsOf.set(layout, ends);
    return ends;
  }

  /**
   * The `wireKey`s of `level`'s wires drawn on their own over their
   * bundles: the selected, the traced, and those crossing into an open
   * composite's frame (M2.13-3: each continues to its own pin, never
   * folded into a bundle at the edge).
   */
  soloWires(level) {
    const path = level.path;
    const solo = new Set(this.tracing?.result?.wires.get(path) ?? []);
    for (const s of this.selected) if (s.kind === 'wire' && s.path === path) solo.add(wireKey(s.wire.written));
    if (level.layout.opened) for (const w of level.layout.wires) if (w.crossing) solo.add(wireKey(w.written));
    return solo;
  }

  /**
   * A panel control's node (ui/lib/schematic-controls.js): a compact box
   * tinted apart from the modules', its label, its type's glyph and its
   * value (both written again in place as the value changes,
   * `updateControls`), an input pin per address at its left and, for a
   * control that writes, an output pin per address at its right.
   */
  controlElement(level, node, baked, text) {
    if (node.via) return this.viaElement(level, node, baked, text);
    const m = baked.m;
    const writer = node.outs.length > 0;
    const group = el('g', { class: `node control ${writer ? 'writer' : 'reader'} ${node.type}${node.via ? ' via' : ''}` });
    group.dataset.address = node.binds[0]?.address ?? '';
    group.dataset.label = node.name;
    group.dataset.part = 'schematic';
    group.dataset.control = node.id;
    const box = bakedRect(baked, node);
    if (box) group.append(el('rect', { class: 'box', rx: 7 * m, ...box }));
    // The band its label sits in, the type's tint.
    const band = bakedRect(baked, { x: node.x, y: node.y, w: node.w, h: CONTROL_HEAD });
    if (band) group.append(el('rect', { class: 'band', rx: 7 * m, ...band }));
    const write = (p, size, attributes, content) => {
      const at = bakedPoint(baked, p);
      const t = el('text', { ...attributes, x: at.x, y: at.y, 'font-size': size * m }, content);
      group.append(t);
      return t;
    };
    const several = Math.max(node.ins.length, node.outs.length) > 1;
    if (text(9)) write({ x: node.x + node.w / 2, y: node.y + 10 }, 9, { class: 'control-label', 'text-anchor': 'middle' }, fitText(node.name, Math.floor((node.w - 6) / 5)));
    const glyph = el('g', { class: 'glyph' });
    group.append(glyph);
    const value = text(8) ? write({ x: node.x + node.w / 2, y: node.y + node.h - 4 }, 8, { class: 'control-value', 'text-anchor': 'middle' }, '') : null;
    // With several pins a side, each is named inside the box; the glyph moves out of their way to the middle.
    const area = several ? { x: node.x + node.w / 2 - 8, y: node.y + CONTROL_HEAD + 2, w: 16, h: node.h - CONTROL_HEAD - 14 } : { x: node.x + 10, y: node.y + CONTROL_HEAD + 2, w: node.w - 20, h: node.h - CONTROL_HEAD - 14 };
    this.controlTexts.set(node.id, { node, value, glyph, baked, area, fraction: undefined, text: undefined, built: this.renderCount });
    for (const pin of [...node.ins, ...node.outs]) {
      const out = pin.direction === 'out';
      const kind = ['pin', pin.shape, 'control-pin', pin.connected ? 'connected' : '', pin.role ? '' : 'unmatched'].filter(Boolean).join(' ');
      const tip = `${pin.address}${out ? ' (sets it)' : writer ? ' (what else drives it)' : ' (reads it)'}${pin.role ? '' : ': not wired here (inside a composite)'}`;
      const data = { class: kind, 'data-address': pin.address, 'data-direction': pin.direction, 'data-label': tip, 'data-part': 'schematic' };
      const shape = bakedPin(baked, level.transform, this.viewport, pin, 3);
      if (shape.circle) group.append(el('circle', { ...data, ...shape.circle }));
      else if (shape.polygon.length) group.append(el('polygon', { ...data, points: shape.polygon.map((p) => `${p.x},${p.y}`).join(' ') }));
      if (several && text(7)) write({ x: pin.x + (out ? -4 : 4), y: pin.y + 2.5 }, 7, { class: 'pin-label', 'text-anchor': out ? 'end' : 'start' }, fitText(pin.label, 6));
    }
    this.updateControl(node.id);
    return group;
  }

  /**
   * A via (ADR 0047 §5): a plate control on the board, a small pad at its
   * place under the live control, its pins on its sides and its name small
   * above it. The control itself is the plate's (Plate and X-ray layers).
   */
  viaElement(level, node, baked, text) {
    const m = baked.m;
    const writer = node.outs.length > 0;
    const group = el('g', { class: `node control via ${writer ? 'writer' : 'reader'} ${node.type}` });
    group.dataset.address = node.binds[0]?.address ?? '';
    group.dataset.label = node.name;
    group.dataset.part = 'schematic';
    group.dataset.control = node.id;
    const box = bakedRect(baked, node);
    if (box) group.append(el('rect', { class: 'box', rx: 3 * m, ...box }));
    if (text(7)) {
      const at = bakedPoint(baked, { x: node.x + node.w / 2, y: node.y - 2 });
      group.append(el('text', { class: 'via-label', x: at.x, y: at.y, 'font-size': 6 * m, 'text-anchor': 'middle' }, fitText(node.name, 14)));
    }
    for (const pin of [...node.ins, ...node.outs]) {
      const out = pin.direction === 'out';
      // ADR 0047 phase 4: in its leg's tone.
      const tone = level.pinTones?.get(pinKey(node.id, out, pin.name));
      const kind = ['pin', tone === 'binding' ? 'tone-leg' : (tone ?? pin.shape), 'control-pin', pin.connected ? 'connected' : '', pin.role ? '' : 'unmatched'].filter(Boolean).join(' ');
      const data = { class: kind, 'data-address': pin.address, 'data-direction': pin.direction, 'data-label': `${pin.address}${out ? ' (sets it)' : ' (reads it)'}`, 'data-part': 'schematic' };
      const shape = bakedPin(baked, level.transform, this.viewport, pin, 2);
      if (shape.circle) group.append(el('circle', { ...data, ...shape.circle }));
      else if (shape.polygon.length) group.append(el('polygon', { ...data, points: shape.polygon.map((p) => `${p.x},${p.y}`).join(' ') }));
    }
    return group;
  }

  /** Control `id`'s value and glyph, written again only when they changed. */
  updateControl(id) {
    const shown = this.controlTexts.get(id);
    if (!shown) return;
    const now = controlValue(shown.node, this.connection?.description, this.cardValues);
    const fraction = controlFraction(shown.node, now);
    // A control of no parameter (a meter, a scope, a button of an input) names what it binds; a value not known yet is a dash.
    const text = now ? controlValueText(now) || '—' : shown.node.outs.length && shown.node.binds.some((b) => b.role === 'parameter') ? '—' : (shown.node.binds[0]?.name ?? '');
    if (shown.value && text !== shown.text) shown.value.textContent = fitText(text, Math.floor((shown.node.w - 4) / 4.4));
    shown.text = text;
    // The glyph's mark moves by whole percent.
    const step = Number.isFinite(fraction) ? Math.round(fraction * 100) : NaN;
    if (Object.is(step, shown.fraction)) return;
    shown.fraction = step;
    const parts = [];
    for (const part of glyphParts(shown.node.type, shown.area, fraction)) {
      const { class: kind, ...a } = part.attributes;
      if (part.tag === 'rect') {
        const r = bakedRect(shown.baked, { x: a.x, y: a.y, w: a.w, h: a.h });
        if (r) parts.push(el('rect', { class: kind, ...r, rx: (a.rx ?? 0) * shown.baked.m }));
      } else if (part.tag === 'circle') {
        const c = bakedPoint(shown.baked, { x: a.cx, y: a.cy });
        parts.push(el('circle', { class: kind, cx: c.x, cy: c.y, r: a.r * shown.baked.m }));
      } else if (part.tag === 'line') {
        const p = bakedPoint(shown.baked, { x: a.x1, y: a.y1 });
        const q = bakedPoint(shown.baked, { x: a.x2, y: a.y2 });
        parts.push(el('line', { class: kind, x1: p.x, y1: p.y, x2: q.x, y2: q.y }));
      } else if (part.tag === 'path') {
        parts.push(el('path', { class: kind, d: bakedPath(shown.baked, a.points) }));
      }
    }
    shown.glyph.replaceChildren(...parts);
  }

  /** Every drawn control's value (a `describe`, a stream frame). */
  updateControls() {
    for (const [id, shown] of this.controlTexts) {
      // A control no longer drawn (its level built again without it) is let go.
      if (!shown.glyph.isConnected && shown.built !== this.renderCount) this.controlTexts.delete(id);
      else this.updateControl(id);
    }
  }

  nodeElement(level, node, baked, text, collapsed = false) {
    if (node.kind === 'control') return this.controlElement(level, node, baked, text);
    const m = baked.m;
    const address = `${level.path}/${node.name}`;
    const isOpen = this.drawn.open.has(address);
    const muted = node.kind === 'instance' ? mutedOf(this.mutedSet, address) : null;
    const slotted = node.kind === 'instance' ? node.slot : null;
    const classes = ['node', node.kind === 'instance' ? '' : 'pins', node.edge ? 'edge' : '', node.composite ? 'composite' : '', isOpen ? 'open' : '', muted ? 'muted' : '', slotted ? 'slot' : '', slotted && !slotted.load ? 'empty' : ''];
    const group = el('g', { class: classes.join(' ').replace(/\s+/g, ' ').trim() });
    if (node.kind === 'instance') {
      group.dataset.address = address;
      group.dataset.label = node.name;
      group.dataset.part = 'schematic';
    }
    const rect = (r, attributes) => {
      const at = bakedRect(baked, r);
      if (at) group.append(el('rect', { ...attributes, ...at }));
    };
    const label = (p, size, attributes, content) => {
      const at = bakedPoint(baked, p);
      group.append(el('text', { ...attributes, x: at.x, y: at.y, 'font-size': size * m }, content));
    };
    // ADR 0047 §7 (phase 4): a chip is a package, a body with its pins as short legs on its edges; nothing else on it
    // looks like a pin (the notch at its top, read as one, is gone).
    rect(node, { class: 'box', rx: CARD_RX * m });
    // A card (the Deck's Wiring boxes' look, 2026-11-02): a header band with its name and module, within HEADER (no layout changes).
    if (node.kind === 'instance') {
      const at = bakedRect(baked, { x: node.x, y: node.y, w: node.w, h: HEADER - 4 });
      // Inset by half the box's 1.5 px edge, so the band never covers it.
      const inset = at && { x: at.x + 0.75, y: at.y + 0.75, width: at.width - 1.5, height: at.height - 0.75 };
      if (inset && inset.width > 0 && inset.height > 0) group.append(el('path', { class: 'head', d: headPath(inset, Math.max(0, CARD_RX * m - 0.75), at.y !== bakedPoint(baked, node).y) }));
    }
    // 2026-10-30: a closed slot's face, its part as on the panel, over this area (ui/controls/schematic-faces.js).
    if (node.face && !isOpen && node.kind === 'instance') {
      const f = node.face;
      group.append(this.faceArea(baked, { ...f, x: node.x + f.dx, y: node.y + f.dy }, address, { path: level.path, slot: node.name, root: address, base: slotted?.part?.base ?? '' }));
    }
    if (node.composite) rect({ x: node.x + 3, y: node.y + 3, w: node.w - 6, h: node.h - 6 }, { class: 'frame', rx: 3 * m });
    // ADR 0047 phase 5: a die's connector on its package's top edge (its parameters' pins in one group, the ribbon from the plate
    // entering there), outlined and labelled with its count; on the die's own strip, the same outline.
    const connector = node.connector ? { x0: node.x + node.connector.dx0, x1: node.x + node.connector.dx1, label: node.connector.label } : node.id === PARAMS && node.connector ? { x0: node.connector.x0, x1: node.connector.x1, label: null } : null;
    if (connector) {
      const r = node.kind === 'instance' ? 3 : 6;
      rect({ x: connector.x0, y: node.y - r, w: connector.x1 - connector.x0, h: 2 * r }, { class: 'connector', rx: r * m });
      // Its label beside it, just above the edge (inside, it would lie on the chip's title).
      if (connector.label && text(7)) label({ x: connector.x1 + 3, y: node.y - 3 }, 6, { class: 'connector-label', 'text-anchor': 'start' }, connector.label);
    }
    if (text(12) && node.kind === 'instance') {
      label({ x: node.x + 8, y: node.y + 14 }, 12, { class: 'name' }, `${node.name}${voicesBadge(slotted)}`);
      label({ x: node.x + 8, y: node.y + 26 }, 9.5, { class: slotted ? 'module slot-content' : 'module' }, node.subtitle ?? node.module);
    }
    // ADR 0037 §7: a slot's "+" pins add an input or an output to its interface (shown in Edit patch only, by the CSS).
    if (slotted && !isOpen && text(9)) {
      for (const side of ['in', 'out']) {
        const at = addPinAt(node, side);
        const p = bakedPoint(baked, { x: at.x + (side === 'out' ? -8 : 8), y: at.y + 3 });
        const plus = el('text', { class: 'add-pin', x: p.x, y: p.y, 'font-size': 11 * m, 'text-anchor': 'middle', 'data-add-pin': side, 'data-address': address }, '+');
        plus.append(el('title', {}, side === 'out' ? `Add an output to ${node.name}` : `Add an input to ${node.name}`));
        group.append(plus);
      }
    }
    if (muted && text(9)) label({ x: node.x + node.w - 8, y: node.y + 14 }, 9, { class: 'muted-mark', 'text-anchor': 'end' }, muted === 'self' ? 'muted' : 'muted inside');
    const metered = node.kind === 'instance' && !isOpen && this.metered === address;
    const bars = [];
    // An open composite's pins drawn at OPEN_PIN_PX on screen at most (zoomed into its inside, they would grow over its frame).
    const radius = isOpen ? Math.min(3, OPEN_PIN_PX / (level.pinK ?? 1)) : 3;
    // A collapsed box (M2.13-2): one pin per group of several, at its middle.
    const anchors = collapsed && node.groups ? groupAnchors(node) : null;
    const grouped = new Set();
    for (const pin of [...node.ins, ...node.outs]) {
      const out = pin.direction === 'out';
      const anchor = anchors?.get(pin.name);
      if (anchor) {
        if (grouped.has(anchor.group)) continue;
        grouped.add(anchor.group);
        const g = anchor.group;
        const address = node.kind === 'instance' ? `${level.path}/${node.name}.${pin.name}` : `${level.path}.${pin.name}`;
        const shape = bakedPin(baked, level.transform, this.viewport, { ...pin, x: anchor.x, y: anchor.y }, radius);
        const prefix = node.kind === 'instance' ? `${level.path}/${node.name}.` : `${level.path}.`;
        const data = {
          class: `pin group ${pin.shape} connected`,
          'data-address': address,
          'data-members': g.pins.map((p) => `${prefix}${p.name}`).join(' '),
          'data-direction': pin.direction,
          'data-label': `${g.label} (${g.pins.length})`,
          'data-part': 'schematic',
        };
        if (shape.circle) group.append(el('circle', { ...data, ...shape.circle }));
        else if (shape.polygon.length) group.append(el('polygon', { ...data, points: shape.polygon.map((p) => `${p.x},${p.y}`).join(' ') }));
        continue;
      }
      const portAddress = node.kind === 'instance' ? `${address}.${pin.name}` : `${level.path}.${pin.name}`;
      // ADR 0037 §7: an unmatched slot port's pin is hollow, the reason in its tooltip.
      const reason = slotted ? unmatchedReason(slotted, pin.name) : null;
      // ADR 0037, editable insides: a slot inside's frame pin not wired inside yet is hollow too.
      const loose = node.kind !== 'instance' && pin.unmatched;
      // ADR 0047 phase 4: a pin in its net's tone (a parameter a knob's leg sets amber, outside and inside its die alike).
      const tone = level.pinTones?.get(pinKey(node.id, out, pin.name));
      const toneClass = tone === 'binding' ? 'tone-leg' : (tone ?? pin.shape);
      const kind = ['pin', toneClass, pin.parameter ? 'parameter' : '', pin.connected ? 'connected' : '', reason || loose ? 'unmatched' : '', this.board?.hiddenKind(pin.shape) ? 'kind-hidden' : ''].filter(Boolean).join(' ');
      // ADR 0047 §7: a package's leg, outside its edge.
      // A top pin's leg stands up from the chip's top edge (ADR 0047 §7), its name in its tooltip.
      if (node.kind === 'instance' && !isOpen && !anchors && text(9)) rect(pin.side === 'top' ? { x: pin.x - 1.5, y: pin.y - 5, w: 3, h: 5 } : { x: out ? pin.x : pin.x - 5, y: pin.y - 1.5, w: 5, h: 3 }, { class: 'leg' });
      // Not `label`: that is the drawing helper above, which the pin labels below call.
      const tip = reason ? `${pin.name}: unmatched, ${reason}` : loose ? `${pin.name}: not wired inside yet` : pin.name;
      const data = { class: kind, 'data-address': portAddress, 'data-direction': pin.direction, 'data-label': tip, 'data-part': 'schematic' };
      const shape = bakedPin(baked, level.transform, this.viewport, pin, radius);
      if (shape.circle) group.append(el('circle', { ...data, ...shape.circle }));
      else if (shape.polygon.length) group.append(el('polygon', { ...data, points: shape.polygon.map((p) => `${p.x},${p.y}`).join(' ') }));
      // A composite's and a frame's pins are labelled by the level's labels (drawLabels), in its units as well.
      if (text(9) && !isOpen && !node.composite && node.kind === 'instance' && pin.side !== 'top') {
        // Beside a face, cut to its column (its whole name in its tooltip).
        label({ x: pin.x + (out ? -6 : 6), y: pin.y + 3.5 }, 10, { class: 'pin-label', 'text-anchor': out ? 'end' : 'start' }, node.face ? fitText(pin.name, FACE_LABEL_CHARS) : pin.name);
      }
      if (metered && pin.shape === 'signal') {
        // Fixed size whatever its state: only the fill's place and width change. An input's inside its box at the left, an output's at the right.
        const bar = el('g', { class: 'meter', 'data-state': 'idle' });
        const x = out ? pin.x - 34 : pin.x + 6;
        const y = pin.y + 5;
        const track = bakedRect(baked, { x, y, w: 28, h: 3 });
        if (track) bar.append(el('rect', { class: 'level', ...track }));
        const at = bakedPoint(baked, { x, y });
        const fill = el('rect', { class: 'level-fill', x: at.x, y: at.y, width: 0, height: 3 * m });
        bar.append(fill);
        const mark = bakedRect(baked, { x, y: y + 1, w: 28, h: 1 });
        if (mark) bar.append(el('rect', { class: 'level-mark', ...mark }));
        group.append(bar);
        bars.push([portAddress, { bar, fill, x: at.x, width: 28 * m }]);
      }
    }
    this.barsOf.set(group, bars);
    return group;
  }

  /**
   * The area of a slot's face (`face`: its rectangle in the level's units,
   * its `file`, `error`), id `id`: a tinted rectangle (what shows where the
   * face is too small to draw) and its corners, unclipped, for the face
   * placed over it (`SchematicFaces.sync`, by the group's screen matrix, so
   * it follows the view, a drag and an open frame alike).
   */
  faceArea(baked, face, id, { path, slot = '', root, base = '' }) {
    const group = el('g', { class: 'face-area' });
    const a = bakedPoint(baked, { x: face.x, y: face.y });
    const b = bakedPoint(baked, { x: face.x + face.w, y: face.y + face.h });
    Object.assign(group.dataset, { face: id, file: face.file, path, slot, root, base, error: face.error ?? '', x0: a.x, y0: a.y, x1: b.x, y1: b.y, nw: face.natural?.w ?? '' });
    const at = bakedRect(baked, face);
    if (at) group.append(el('rect', { class: 'face-back', rx: 6 * baked.m, ...at }));
    return group;
  }

  /** The plate measured again (ADR 0047 §5): the board laid out again, what did not move kept on screen. */
  relayoutTop() {
    this.facesResized();
  }

  /** The device view's state changed (a layer, a kind): drawn again. */
  redrawAll() {
    this.schedule();
  }

  /** The faces' content changed size (a part read, a skin loaded): laid out again at the measured sizes, what did not move kept on screen. */
  facesResized() {
    if (this.faceRelayout) return;
    this.faceRelayout = true;
    requestAnimationFrame(() => {
      this.faceRelayout = false;
      if (!this.graph) return;
      const old = new Map(this.layouts);
      this.layouts.clear();
      this.dieOrders?.clear();
      // Laid out again at the measured sizes: no layout before is kept.
      this.layoutEpoch = (this.layoutEpoch ?? 0) + 1;
      this.view = rebase(this.view, (level) => old.get(level) ?? null, (level) => this.layoutOf(level));
      this.selected = reselectAll(this.selected, (level) => this.layoutOf(level));
      this.schedule();
    });
  }

  /** The face controls bound to what the pointer is on, what is selected or a menu's target, lit. */
  lightFaces() {
    this.faces?.light(hotAddresses([...this.selected, this.menuState?.target.hit, this.hovered, this.hoveredPort]));
  }

  /** The level bars of every node drawn. */
  collectBars() {
    this.bars.clear();
    for (const drawn of this.groups.values()) {
      for (const { el: group } of drawn.nodeCache.values()) for (const [address, bar] of this.barsOf.get(group) ?? []) this.bars.set(address, bar);
    }
  }

  /** The element drawn for `hit` (an instance's group, a wire, a pin), or null when it is not drawn. */
  partElement(hit) {
    if (hit?.kind === 'instance') return this.nodeGroup(hit.address);
    if (hit?.kind === 'control') return this.groups.get(hit.path)?.nodeCache.get(hit.node.id)?.el ?? null;
    if (hit?.kind === 'wire') return this.groups.get(hit.path)?.wireCache.get(hit.wire.id)?.el ?? null;
    if (hit?.kind === 'port') {
      // A frame's pin: its frame's group, by the frame's id.
      const group = hit.node.kind === 'instance' ? this.nodeGroup(`${hit.path}/${hit.node.name}`) : (this.groups.get(hit.path)?.nodeCache.get(hit.node.id)?.el ?? null);
      for (const pin of group?.querySelectorAll('.pin') ?? []) {
        if (pin.dataset.address === hit.address && pin.dataset.direction === hit.port.direction) return pin;
      }
      // A member of a collapsed group (M2.13-2): the group's pin is what is drawn of it.
      for (const pin of group?.querySelectorAll('.pin') ?? []) {
        if (pin.dataset.members?.split(' ').includes(hit.address) && pin.dataset.direction === hit.port.direction) return pin;
      }
    }
    return null;
  }

  /** Class `name` on `element` alone, written only when it moves. */
  mark(name, element) {
    const had = this.marked[name];
    if (had === element) return;
    had?.classList.remove(name);
    element?.classList.add(name);
    this.marked[name] = element;
  }

  /** Class `selected` on `elements` (a Set) alone, each written only when it changes. */
  markSelected(elements) {
    for (const had of this.marked.selected) if (!elements.has(had)) had.classList.remove('selected');
    for (const element of elements) if (!this.marked.selected.has(element)) element.classList.add('selected');
    this.marked.selected = elements;
  }

  /** The selection, and a menu's target or the wire under the pointer, marked on their elements (built again or not). */
  applyMarks() {
    this.svg.classList.toggle('many', this.selected.length > MANY_MARKS);
    this.markSelected(new Set(this.selected.map((s) => this.partElement(s)).filter(Boolean)));
    this.mark('hover', this.partElement(this.menuState?.target.hit ?? this.hovered));
    this.syncHalo();
    this.lightFaces();
  }

  /** The wire under the pointer (a hit, or null), marked. */
  hoverWire(hit) {
    this.hovered = hit;
    this.mark('hover', this.partElement(this.menuState?.target.hit ?? hit));
    this.lightFaces();
  }

  /**
   * Each selected wire drawn again above the other wires of its level,
   * thick, over a soft halo: two paths in the level's overlay (between its
   * wires and its boxes) with the wire's own `d`, copied whenever it
   * differs (a new bake, a drag that rewrites it, a cancelled drag).
   * Nothing else is written: the wire keeps its place among the others.
   * Each selected pin (a disc; not one drawn as a polygon, past 1e7 px)
   * gets a ring of twice its radius in its box's group, which a drag moves
   * with the box. What is no longer selected or drawn loses its own.
   */
  syncHalo() {
    const rings = new Map();
    const halos = new Map();
    // A wire raised over the others of its level (in `path`), in its tone.
    const raise = (path, wire, element) => {
      const overlay = this.groups.get(path)?.overlay;
      if (!overlay || !element || halos.has(element)) return;
      const halo = this.halos.get(element) ?? { under: el('path', { class: 'halo' }), over: el('path') };
      const { under, over } = halo;
      if (under.parentNode !== overlay) overlay.append(under, over);
      const d = element.getAttribute('d');
      if (over.getAttribute('d') !== d) {
        under.setAttribute('d', d);
        over.setAttribute('d', d);
      }
      const entry = this.drawn?.levels.find((l) => l.path === path);
      const classes = ['wire', entry ? this.toneClass(entry, wire) : wire.shape, wire.dashed ? 'dashed' : '', 'raised'].filter(Boolean).join(' ');
      if (over.getAttribute('class') !== classes) over.setAttribute('class', classes);
      halos.set(element, halo);
    };
    for (const s of this.selected.length > MANY_MARKS ? [] : this.selected) {
      const element = this.partElement(s);
      // ADR 0047 phase 4: a pin selected on a board shows its net, outside its package and inside its die together.
      if (s.kind === 'port' && this.drawn) {
        for (const { path, wire } of portNet(this.drawn.levels, s)) {
          if (!this.drawn.levels.find((l) => l.path === path)?.layout.board) continue;
          raise(path, wire, this.groups.get(path)?.wireCache.get(wire.id)?.el ?? null);
        }
      }
      // 2026-10-31: a selected wire followed into a die drawn at its end (the zoom opened it) is raised there too.
      if (s.kind === 'wire' && this.drawn) {
        for (const { path, wire } of wireNet(this.drawn.levels, s)) raise(path, wire, this.groups.get(path)?.wireCache.get(wire.id)?.el ?? null);
      }
      if (!element) continue;
      if (s.kind === 'port' && element.localName === 'circle') {
        const ring = this.rings.get(element) ?? el('circle', { class: 'ring' });
        if (ring.parentNode !== element.parentNode) element.parentNode.append(ring);
        for (const [name, value] of [['cx', element.getAttribute('cx')], ['cy', element.getAttribute('cy')], ['r', String(2 * Number(element.getAttribute('r')))]]) {
          if (ring.getAttribute(name) !== value) ring.setAttribute(name, value);
        }
        rings.set(element, ring);
      } else if (s.kind === 'wire') raise(s.path, s.wire, element);
    }
    for (const [element, ring] of this.rings) if (rings.get(element) !== ring) ring.remove();
    for (const [element, halo] of this.halos) {
      if (halos.get(element) === halo) continue;
      halo.under.remove();
      halo.over.remove();
    }
    this.rings = rings;
    this.halos = halos;
  }

  /**
   * A drag in progress: its box, the wires that change with it and an open
   * composite's inside follow it, in place (ui/lib/schematic-drag.js),
   * built again or not. The box moves in whole layout units, as it is
   * stored, so the release draws it where it was let go. Cheap when nothing
   * moved: a redraw during the drag (a stream frame) writes nothing.
   */
  applyDrag() {
    const gesture = this.gesture;
    if (!gesture?.follow || !gesture.moved || !this.drawn) return;
    gesture.follow.apply({ layout: this.layoutOf(gesture.hit.level), levels: this.drawn.levels, groups: this.groups, to: dragTo(gesture) });
    this.syncHalo();
    // The faces of the boxes dragged ride with them.
    this.faces?.sync(this.drawn);
  }

  /** The drag's next step at the next frame: one per frame, however many moves. */
  scheduleDrag() {
    if (this.dragPending) return;
    this.dragPending = true;
    requestAnimationFrame(() => {
      this.dragPending = false;
      this.applyDrag();
    });
  }

  drawCrumbs() {
    this.drawInsideNote();
    const crumbs = breadcrumbs(this.drawn);
    const key = `${this.graph.project}\n${crumbs.map((c) => c.path).join('\n')}`;
    if (key === this.crumbKey) return;
    this.crumbKey = key;
    // Nothing selected, the sidebar names the level shown.
    if (!this.selected.length) this.showSide();
    // The levels drawn, for the Deck's bar (its Layer buttons follow the zoom).
    this.dispatchEvent(new CustomEvent('signal-board-levels', { detail: crumbs.map((c) => ({ name: c.name, path: c.path })) }));
    this.crumbs.replaceChildren(
      ...crumbs.map((crumb, i) => {
        const button = html('button', { type: 'button', textContent: i === 0 ? this.graph.project ?? 'project' : crumb.name });
        button.addEventListener('click', () => this.goTo(crumb.path));
        return button;
      }),
    );
    this.fitCrumbs();
  }

  /**
   * The breadcrumbs cut in the middle to fit the toolbar (2026-10-22: never
   * wrapping over the drawing, nor scrolling): the top level and the
   * innermost stay, the ones after the first hidden one by one behind a
   * "…" until the rest fit (the last cut short, `text-overflow`, if even
   * that is too wide).
   */
  fitCrumbs() {
    const buttons = [...this.crumbs.children].filter((b) => b.tagName === 'BUTTON');
    this.crumbs.querySelector('.cut')?.remove();
    for (const b of buttons) b.hidden = false;
    if (buttons.length < 3 || this.crumbs.scrollWidth <= this.crumbs.clientWidth) return;
    const cut = html('span', { className: 'cut', textContent: '…' });
    buttons[0].after(cut);
    for (let i = 1; i < buttons.length - 1 && this.crumbs.scrollWidth > this.crumbs.clientWidth; i++) buttons[i].hidden = true;
    cut.title = buttons.filter((b) => b.hidden).map((b) => b.textContent).join(' / ');
  }

  /** ADR 0037, editable insides: the note over a slot's inside shown as the innermost level (`insideBanner`). */
  drawInsideNote() {
    const shown = editLevel(this.drawn);
    const note = this.graph && this.drawn ? insideBanner(this.graph, shown.level, shown.path || null) : null;
    const text = note?.text ?? '';
    if (this.insideNote.textContent !== text) this.insideNote.textContent = text;
    this.insideNote.classList.toggle('shown', Boolean(note));
    this.insideNote.classList.toggle('read-only', Boolean(note && !note.own));
  }

  /** The level shown: the deepest breadcrumb's (`""` the top level, else its composite). */
  currentLevel() {
    return this.drawn ? breadcrumbs(this.drawn).at(-1).level : '';
  }

  /**
   * Back out to the level at `path` (a breadcrumb; ADR 0047 §8): the view
   * travels until that level's chip fills it (the whole top level for the
   * top's), and what is open below it is left when it arrives.
   */
  goTo(path) {
    if (path === '') {
      if (!this.drawn || !this.pinned.size) {
        this.fitTop();
        return;
      }
      const from = reroot(this.view, (l) => this.layoutOf(l), '');
      this.travel({ ...from, path: '' }, { ...this.fitAll(), path: '' }, () => {
        this.pinned = new Set();
      });
      return;
    }
    const framed = this.frameView(path);
    const deeper = [...this.pinned].filter((open) => open !== path && open.startsWith(`${path}/`));
    const below = () => {
      for (const open of deeper) this.pinned.delete(open);
    };
    if (framed) this.travel(framed.from, framed.to, below);
    else {
      below();
      this.schedule();
    }
  }

  /**
   * The views (both in the coordinates of its parent level) from the view
   * now to the one that zooms into the chip at instance `path` (ADR 0047
   * §8, `zoomInView`): its package filling the stage, its die readable; null
   * when it is not drawn or has no inside.
   */
  frameView(path) {
    if (!this.drawn) return null;
    const cut = path.lastIndexOf('/');
    const parentPath = path.slice(0, cut);
    const parent = this.levelOf(parentPath);
    const node = parent?.layout.nodes.find((n) => n.kind === 'instance' && n.name === path.slice(cut + 1));
    const inner = node?.composite ? this.layoutOf(insideKey(node)) : null;
    const rect = nodeRect(this.drawn, path);
    if (!node || !inner || !rect) return null;
    // ADR 0047 §8 (the owner's verdict on 9e81dc8): the camera frames the package; its die is scaled into it.
    const dieK = parent.transform.k * drawnInside(node, inner).link.k;
    const target = rect;
    // In the parent level's own coordinates as drawn (the view's level may be shallower than it).
    const from = { ...parent.transform, path: parentPath };
    const to = { ...zoomInView(from, target, this.viewport, dieK, MARGIN_PX), path: parentPath };
    return { from, to };
  }

  /**
   * The view's travel from `from` to `to` (two views of one level's
   * coordinates) in ZOOM_MS (ADR 0047 §8; at once with reduced motion), and
   * `done` when it arrives. A press, the wheel or a key stops it where it is.
   */
  travel(from, to, done = null, progress = null) {
    this.stopZoom();
    this.zoomedOut = false;
    const reduced = globalThis.matchMedia?.('(prefers-reduced-motion: reduce)')?.matches;
    if (reduced || typeof requestAnimationFrame !== 'function') {
      progress?.(1);
      this.setView(to);
      done?.();
      this.schedule();
      return;
    }
    const zoom = { from, to, start: null, done, progress };
    this.zooming = zoom;
    const step = (now) => {
      if (this.zooming !== zoom) return;
      zoom.start ??= now;
      const t = Math.min(1, (now - zoom.start) / ZOOM_MS);
      zoom.progress?.(ease(t));
      this.view = { ...tween(from, to, ease(t)), path: from.path };
      if (t >= 1) {
        this.zooming = null;
        zoom.done?.();
      } else requestAnimationFrame(step);
      this.render();
    };
    requestAnimationFrame(step);
  }

  /** The travel stopped where it is (a press, the wheel, a key, Fit). */
  stopZoom() {
    // What it would do on arriving is done at once (a die zoomed out of is left); the view stays where it is.
    const zoom = this.zooming;
    this.zooming = null;
    if (zoom) {
      zoom.progress?.(1);
      zoom.done?.();
    }
  }

  /**
   * Composite instance `hit` (a chip on the board) zoomed into (ADR 0047
   * §8, phase 3; formerly opened in place): its die is drawn in its package
   * (pinned, one per level, `pinOne`), and the view travels until the
   * package fills the stage and the die is readable, everything around
   * fading. Nothing moves. Whether it zooms: a library composite (its
   * inside unknown) does not.
   */
  /** Show Chip (the owner's, 2026-11-02): the view travels until the chip at `address` fills the stage; its inside shows as the zoom brings it. */
  showChip(address) {
    const hit = this.hitOfInstance?.(address);
    if (hit && this.openInPlace(hit)) return;
    const framed = this.frameView(address);
    if (framed) this.travel(framed.from, framed.to);
  }

  openInPlace(hit) {
    if (hit?.kind !== 'instance' || hit.node.kind !== 'instance' || !hit.node.composite) return false;
    // A package zoomed into already (a click on its die's empty space): selected only, the view where the person put it;
    // one whose die is still mostly transparent (2026-10-31: opened by the zoom, the click hitting its package) travels in.
    if (this.drawn?.open.has(hit.address) && !(this.levelOf(hit.address)?.opacity < HIT_OPACITY)) return false;
    if (!this.layoutOf(insideKey(hit.node)) || !chain((level) => this.layoutOf(level), hit.address)) return false;
    this.pinned = pinOne(this.pinned, hit.address);
    const framed = this.frameView(hit.address);
    if (framed) this.travel(framed.from, framed.to);
    else this.schedule();
    return true;
  }

  /**
   * Out of the chip at `address` (Escape, Close; ADR 0047 §8): the view
   * travels back until its parent fills the stage (its parent's chip
   * framed, or the whole top level), and its die, faded as it shrinks, is
   * left when it arrives.
   */
  closeInPlace(address) {
    const parent = address.slice(0, address.lastIndexOf('/'));
    // Asked again while travelling out of it (a second Escape): it is left now, and the travel goes on up a level.
    if (this.zooming?.leaving === address) {
      this.pinned = unpin(this.pinned, address);
      if (this.revealPinned) this.revealPinned = unpin(this.revealPinned, address);
      if (parent) this.closeInPlace(parent);
      return;
    }
    const leave = () => {
      this.pinned = unpin(this.pinned, address);
      if (this.revealPinned) this.revealPinned = unpin(this.revealPinned, address);
    };
    if (!parent) {
      const from = reroot(this.view, (l) => this.layoutOf(l), '');
      this.travel({ ...from, path: '' }, { ...this.fitAll(), path: '' }, leave);
      if (this.zooming) this.zooming.leaving = address;
      return;
    }
    const framed = this.frameView(parent);
    if (framed) {
      this.travel(framed.from, framed.to, leave);
      if (this.zooming) this.zooming.leaving = address;
    }
    else {
      leave();
      this.schedule();
    }
  }

  /**
   * Zoomed out past the innermost die's threshold (ADR 0047 §8: its text
   * under FADE_FROM_PX on screen) by the person (the wheel, a pinch, a key):
   * that level is left, as Escape leaves it. Whether one was.
   */
  leaveFaded() {
    if (!this.zoomedOut || this.zooming) return false;
    this.zoomedOut = false;
    // Innermost first, as far out as the zoom went (several thresholds at once): a die no longer shown at all (`shownOpacity` 0).
    let left = false;
    for (const level of [...(this.drawn?.levels ?? [])].reverse()) {
      if (!level.parent || level.opacity > 0) break;
      this.pinned = unpin(this.pinned, level.path);
      if (this.revealPinned) this.revealPinned = unpin(this.revealPinned, level.path);
      left = true;
    }
    return left;
  }

  /**
   * Zoomed in by the person (the wheel, a pinch, a key; 2026-10-31, the
   * owner: "the microscope view should appear by itself while zooming in"):
   * the chip whose die comes over its threshold about the zoom's point
   * opens (`risen`, pinned as a click pins it), and the chips in its die
   * the same way, recursively. Its die fades in by `shownOpacity`, the
   * curve zooming out fades it out by, from 0 where `leaveFaded` leaves it.
   * The selection is never touched. Whether one opened.
   */
  openRisen() {
    const anchor = this.zoomedIn;
    this.zoomedIn = null;
    if (!anchor || this.zooming || !this.drawn) return false;
    const layoutOf = (level) => this.layoutOf(level);
    let opened = false;
    for (let i = 0; i < MAX_DEPTH; i++) {
      const path = risen({ drawn: this.drawn, layoutOf, viewport: this.viewport, anchor });
      if (!path || this.pinned.has(path)) break;
      this.pinned = pinOne(this.pinned, path);
      this.drawn = scene({ layoutOf, view: this.view, viewport: this.viewport, pinned: this.pinned });
      opened = true;
      // One opened already past its band's start (a small project whose dies are readable fitted, a step of a mouse's
      // wheel across the whole band) does not pop in: it fades in over RISE_MS too (`applyRise`).
      const reduced = globalThis.matchMedia?.('(prefers-reduced-motion: reduce)')?.matches;
      if (!reduced && typeof requestAnimationFrame === 'function') (this.rising ??= new Map()).set(path, { start: null });
    }
    return opened;
  }

  /** Each die the zoom just opened shown at most as far as RISE_MS since it opened lets it (`openRisen`): the next frame asked for until it is whole. */
  applyRise() {
    if (!this.rising?.size || !this.drawn) return;
    const now = globalThis.performance?.now?.() ?? Date.now();
    let more = false;
    for (const [path, rise] of this.rising) {
      const level = this.drawn.levels.find((l) => l.path === path);
      rise.start ??= now;
      const ramp = Math.min(1, (now - rise.start) / RISE_MS);
      if (!level || ramp >= 1) {
        this.rising.delete(path);
        continue;
      }
      level.opacity = Math.min(level.opacity, ramp);
      more = true;
    }
    if (more) this.schedule();
  }

  /**
   * Each die drawn as far as its scale shows it (ADR 0047 §8: its text
   * fading in from 4 px to 7 px on screen), and what is around it in its
   * parent at `surroundOpacity` (down to about a fifth), the plate's face
   * with the top level's.
   */
  applyDepth() {
    let top = 1;
    for (const level of this.drawn?.levels ?? []) {
      const group = this.groups.get(level.path);
      if (!group?.g?.style) continue;
      const opacity = level.parent ? level.opacity : 1;
      const text = opacity < 1 ? String(Math.round(opacity * 1000) / 1000) : '';
      if (group.g.style.opacity !== text) group.g.style.opacity = text;
      const parent = level.parent && this.groups.get(level.parent.path);
      if (parent?.g?.style) {
        const around = String(Math.round(surroundOpacity(opacity) * 1000) / 1000);
        if (parent.g.style.getPropertyValue('--surround') !== around) parent.g.style.setProperty('--surround', around);
        const title = String(Math.round((1 - opacity) * 1000) / 1000);
        if (parent.g.style.getPropertyValue('--title') !== title) parent.g.style.setProperty('--title', title);
        if (level.parent.path === '') top = surroundOpacity(opacity);
      }
    }
    const plate = String(Math.round(top * 1000) / 1000);
    if (this.style && this.style.getPropertyValue('--signal-surround') !== plate) this.style.setProperty('--signal-surround', plate);
  }

  /** Whether a click at `at` (screen px, at `time`) is the second of a double-click whose first opened or closed a composite (`last`, else `lastToggle`). */
  secondClick(at, time, last = this.lastToggle) {
    return Boolean(last) && time - last.time <= DOUBLE_MS && Math.hypot(at.x - last.at.x, at.y - last.at.y) <= DOUBLE_PX;
  }

  // Input.

  point(event) {
    const rect = this.svg.getBoundingClientRect();
    return { x: event.clientX - rect.left, y: event.clientY - rect.top };
  }

  pointerDown(event) {
    this.stopZoom();
    // A control-click is the Mac's right click: the context menu's, not a press.
    if (event.button !== 0 || (MAC && event.ctrlKey) || !this.drawn) return;
    // A slot's "+" pin (ADR 0037 §7): its interface editor, with a port to add on that side.
    const plus = event.target?.closest?.('[data-add-pin]');
    if (plus && this.editor.editing) {
      event.preventDefault();
      this.editor.addPort(plus.dataset.address, plus.dataset.addPin);
      return;
    }
    // Another press while one is held: the first is let go, as cancelled.
    if (this.gesture) this.cancelGesture();
    this.focus({ preventScroll: true });
    const at = this.point(event);
    // ADR 0047 §5: under the opaque plate the board is not hit (a press there pans).
    const hit = this.hitAt(at);
    this.svg.setPointerCapture?.(event.pointerId);
    // Shift or ⌘ adds to the selection or takes out of it.
    const additive = event.shiftKey || event.metaKey || (!MAC && event.ctrlKey);
    const base = { start: at, last: at, hit, moved: false, additive, pointer: event.pointerId };
    // Shift- or ⌘-drag (Ctrl-drag off a Mac) on the background: the marquee (a plain drag pans).
    // On the Deck (ADR 0051's amendment of 2026-11-02) the left button never pans: a plain drag there is a marquee.
    const deck = this.onDeck();
    if (marqueeStarts(hit, event, MAC, deck)) {
      this.gesture = { ...base, marquee: true, plain: !additive };
      return;
    }
    // Edit patch: a press on an output starts a connection (a Shift- or
    // ⌘-click selects the pin instead).
    // Patching and moving happen at the innermost open level only (M2.13-3): around it a press selects or pans.
    const own = editable(this.drawn, hit);
    if (!additive && own && this.editor.starts(hit)) {
      this.gesture = { ...base, connect: true };
      this.editor.connectStart(hit, at);
      return;
    }
    // The level's scale is kept from the start: a render during the drag
    // (a push, a zoom) may replace the group or close the level. A box of
    // a group selected moves the group's boxes of its level with it.
    // A panel control has no position of its own: a drag of it moves its host, which it rides beside (ui/lib/schematic-controls.js).
    // ADR 0047 §5: a via is where its control is on the plate: it does not move, a drag of it pans.
    const dragged = hit.kind === 'control' ? (hit.node.via ? null : this.controlHost(hit)) : hit;
    const k = dragged?.kind === 'instance' ? this.levelOf(dragged.path)?.transform.k : undefined;
    // A drag moves a box of the level edited; in Edit patch a box around it
    // is held (not moved, said so); anything else pans: empty space, an open
    // frame's body, and outside Edit patch a box that does not move (`dragAction`).
    const movable = Boolean(k && own && this.nodeGroup(dragged.address));
    const action = dragged ? dragAction({ hit: dragged, own, movable, frame: openFrameHit(this.drawn, dragged), editing: this.editor.editing, additive }) : 'pan';
    const follow = action === 'move' ? new DragFollow(dragged.level, dragGroup(this.selected, dragged)) : null;
    const held = action === 'hold';
    // The press's own part (`clicked`) is what a click selects; `hit` is what a drag moves.
    this.gesture = { ...base, hit: follow || held ? dragged : hit, clicked: hit, k, follow, held, still: deck && action === 'pan' };
  }

  /** What is at screen point `at`: under the opaque plate (ADR 0047 §5) the background, else the drawing's hit. */
  hitAt(at) {
    return this.board?.covered ? { kind: 'background', path: '', level: '' } : hitTest(this.drawn, at);
  }

  /** The instance hit of control `hit`'s host box, at its level; null when it is not laid out. */
  controlHost(hit) {
    const level = this.levelOf(hit.path);
    const node = level?.layout.nodes.find((n) => n.kind === 'instance' && n.name === hit.node.host);
    return node ? instanceHit(level, node) : null;
  }

  nodeGroup(address) {
    const cut = address.lastIndexOf('/');
    return this.groups.get(address.slice(0, cut))?.nodeCache.get(address.slice(cut + 1))?.el ?? null;
  }

  pointerMove(event) {
    const at = this.point(event);
    const gesture = this.gesture;
    if (!gesture) {
      this.hover(at);
      return;
    }
    if (event.pointerId !== gesture.pointer) return;
    if (!gesture.moved && Math.hypot(at.x - gesture.start.x, at.y - gesture.start.y) > DRAG_PX) {
      gesture.moved = true;
      // Its level drawn again unbundled, so that the wires of a box dragged follow it.
      if (gesture.follow) this.schedule();
    }
    if (gesture.connect) {
      this.editor.connectMove(at);
      return;
    }
    if (!gesture.moved) return;
    const last = gesture.last;
    gesture.last = at;
    if (gesture.marquee) this.showMarquee(gesture);
    else if (gesture.follow) this.scheduleDrag();
    else if (gesture.held) {
      // A box around the open composite (M2.13-3): not moved, and said so once.
      if (!gesture.said) this.say(`Not moved: ${gesture.hit.address} is around the open ${editLevel(this.drawn).path}; close it (×) first`);
      gesture.said = true;
    } else if (!gesture.still) this.setView(pan(this.view, at.x - last.x, at.y - last.y));
  }

  /** The marquee's rectangle on screen, from the press to the pointer (`{x, y, w, h}`, `w` and `h` positive). */
  marqueeRect(gesture) {
    const x = Math.min(gesture.start.x, gesture.last.x);
    const y = Math.min(gesture.start.y, gesture.last.y);
    return { x, y, w: Math.abs(gesture.last.x - gesture.start.x), h: Math.abs(gesture.last.y - gesture.start.y) };
  }

  showMarquee(gesture) {
    const r = this.marqueeRect(gesture);
    Object.assign(this.marquee.style, { transform: `translate(${Math.round(r.x)}px, ${Math.round(r.y)}px)`, width: `${Math.round(r.w)}px`, height: `${Math.round(r.h)}px`, visibility: 'visible' });
  }

  hideMarquee() {
    this.marquee.style.visibility = 'hidden';
  }

  levelOf(path) {
    return this.drawn.levels.find((l) => l.path === path);
  }

  pointerUp(event) {
    const gesture = this.gesture;
    if (!gesture || event.pointerId !== gesture.pointer) return;
    this.gesture = null;
    const at = this.point(event);
    if (gesture.connect && gesture.moved) {
      this.editor.connectEnd(this.hitAt(at));
      return;
    }
    if (gesture.connect) this.editor.cancelConnect();
    if (gesture.marquee) {
      this.hideMarquee();
      if (gesture.moved) {
        gesture.last = at;
        // What it takes (boxes, panel controls, the wires between the boxes) is added to the selection (a plain one's replaces it).
        const taken = inside(this.drawn, this.marqueeRect(gesture));
        this.select(gesture.plain ? taken : union(this.selected, taken));
        return;
      }
      // A plain press on the Deck's background that did not move: a click there (the selection let go).
      if (!gesture.plain) return;
    }
    if (!gesture.moved) {
      // The selection before a click, unless it is a double-click's second: a double-click gives it back (`doubleClick`).
      if (!this.secondClick(at, event.timeStamp, this.lastClick)) this.lastClick = { at, time: event.timeStamp, selected: this.selected };
      // The second click of a double-click on what the first opened or closed: the double-click's alone (`doubleClick`).
      if (this.secondClick(at, event.timeStamp)) return;
      const pressed = gesture.clicked ?? gesture.hit;
      const hit = pressed.kind === 'background' ? null : pressed;
      // A bundle (M2.13-2): its wires, selected together; they are then drawn on their own, so a second click takes one.
      // A collapsed port group (M2.13-2): its members, never one picked for the user.
      if (hit?.kind === 'group') {
        this.select(gesture.additive ? union(this.selected, hit.ports) : hit.ports);
        return;
      }
      if (hit?.kind === 'bundle') {
        this.select(gesture.additive ? union(this.selected, hit.wires) : bundleClick(this.selected, hit, () => this.singleHit(hit, at)));
        return;
      }
      if (gesture.additive) {
        if (hit) this.select(toggled(this.selected, hit));
      } else {
        this.select(hit ? [hit] : []);
        // A plain click on a closed composite's chip zooms into it (ADR 0047 §8);
        // one on its face only selects it (a click beside a knob would open it all the time; a double-click enters).
        if (!gesture.fromFace && this.openInPlace(hit)) this.lastToggle = { at, time: event.timeStamp, hit };
      }
      return;
    }
    // A drag whose level is no longer the innermost open one (a zoom opened another meanwhile) moves nothing (M2.13-3).
    if (gesture.follow && !editable(this.drawn, gesture.hit)) {
      gesture.follow.restore();
      this.schedule();
      this.say(`Not moved: ${gesture.hit.address} is around the open ${editLevel(this.drawn).path}`);
      return;
    }
    if (gesture.follow) {
      this.drop(gesture, at);
      // Its level bundled again.
      this.schedule();
    }
  }

  /**
   * A drag of `gesture` let go at `at`: every box it moved (its group's,
   * each by as much as the one dragged) kept until the pushed `graph` holds
   * it and written, one `schematic.move` (its `moves` form for a group).
   */
  drop(gesture, at) {
    const { node, level, path } = gesture.hit;
    gesture.last = at;
    const to = dragTo(gesture);
    const dx = to.x - node.x;
    const dy = to.y - node.y;
    const byName = new Map((this.layoutOf(level)?.nodes ?? []).filter((n) => n.kind === 'instance').map((n) => [n.name, n]));
    const moves = [];
    for (const name of gesture.follow.names) {
      const box = name === node.name ? node : byName.get(name);
      if (box) moves.push({ instance: name, x: box.x + dx, y: box.y + dy });
    }
    // Drawn at the next frame from the layout with them, which is what the
    // drag showed; kept while written (`pending`) and until a graph holds them.
    if (!this.moved.has(level)) this.moved.set(level, new Map());
    const kept = this.moved.get(level);
    for (const m of moves) kept.set(m.instance, { x: m.x, y: m.y, pending: true });
    const old = new Map(this.layouts);
    const before = (l) => old.get(l) ?? null;
    this.layouts.delete(level);
    // Inside a composite the view is in (its breadcrumb), that inside
    // stays where it is and the levels around it are fitted to it again;
    // elsewhere what did not move stays (and an inside seen from outside
    // is fitted to its box again).
    const viewed = this.view.path ?? '';
    const within = path !== '' && (viewed === path || viewed.startsWith(`${path}/`));
    this.view = within ? reroot(this.view, before, path) : rebase(this.view, before, (l) => this.layoutOf(l));
    // What the drag wrote put back (a cluster's label hidden shown again):
    // the redraw at the next frame, before it is painted, draws the boxes
    // and labels where they were let go.
    gesture.follow.restore();
    this.schedule();
    // ADR 0037, editable insides: a slot's read-only inside is not written; its boxes stay where they were let go for now.
    if (isPreviewLevel(level)) {
      for (const m of moves) kept.get(m.instance).pending = false;
      this.say('Moved here only: a read-only inside is written when an edit makes it the slot’s own');
      return;
    }
    // A group too large for one message goes as several (`moveMessages`).
    const gen = this.projectGen ?? 0;
    for (const message of moveMessages(level, moves)) {
      const mine = (message.moves ?? [message]).map((m) => [m.instance, kept.get(m.instance)]);
      const settle = (failed) => {
        // Written for a project no longer shown: its moves went with it.
        if (gen !== (this.projectGen ?? 0)) return;
        let changed = false;
        for (const [name, at] of mine) {
          if (kept.get(name) !== at) continue;
          at.pending = false;
          // Not written: the box goes back to where the graph has it.
          if (failed) changed = kept.delete(name) || changed;
        }
        if (changed) {
          this.layouts.delete(level);
          this.schedule();
        }
      };
      // ADR 0049: of the opening the graph shown is of.
      const request = this.connection?.request?.(named(message, graphGeneration(this.graph)));
      if (!request) settle(true);
      else
        request.then(
          () => settle(false),
          (error) => {
            settle(true);
            this.say(`Not moved: ${error.message}`);
          },
        );
    }
  }

  cancelGesture() {
    this.gesture?.follow?.restore();
    if (this.gesture?.follow) this.schedule();
    if (this.gesture?.marquee) this.hideMarquee();
    if (this.gesture?.connect) this.editor.cancelConnect();
    this.gesture = null;
    this.syncHalo();
  }

  hover(at) {
    if (!this.drawn) return;
    const hit = this.hitAt(at);
    this.hoveredPort = hit.kind === 'port' ? hit : null;
    this.hoverWire(hit.kind === 'wire' ? hit : null);
    // A closed composite's box or pin under the pointer: its pins say where they go inside.
    const box = (hit.kind === 'instance' || hit.kind === 'port') && hit.node.kind === 'instance' && hit.node.composite ? `${hit.path}/${hit.node.name}` : null;
    this.hoverBox(box && !this.drawn.open.has(box) ? box : null);
    if (hit.kind === 'port' && (hit.node.composite || hit.node.kind !== 'instance')) {
      // A boundary pin: its label's whole text, which a small box shows cut short.
      this.showTip(this.pinLabel(hit.node.kind === 'instance', hit.address, hit.port.name, true), at);
      return;
    }
    if (hit.kind === 'bundle') {
      this.showTip(bundleText(hit.bundle), at);
      return;
    }
    if (hit.kind === 'control') {
      // A panel control: what it is and what it binds.
      const node = hit.node;
      this.showTip([`${TYPE_NAMES[node.type] ?? node.type} “${node.name}” (panel)`, ...node.binds.map((b) => `${b.writes ? 'sets' : 'reads'} ${b.address}`)].join('\n'), at);
      return;
    }
    if (hit.kind === 'group') {
      // A collapsed port group (M2.13-2): its members; zoom in to take one.
      this.showTip([`${hit.label} (${hit.ports.length})`, ...hit.ports.map((p) => p.address)].join('\n'), at);
      return;
    }
    if (hit.kind !== 'wire') {
      this.hideTip();
      return;
    }
    const converters = hit.wire.converters ?? [];
    this.showTip(converters.length ? `${hit.from} → ${hit.to}: ${converters.map(converterText).join('; ')}` : `${hit.from} → ${hit.to}`, at);
  }

  /** `hit`, or for a bundle (M2.13-2) the hit of its wire nearest screen `point`: what a menu acts on, one wire. */
  singleHit(hit, point) {
    if (hit.kind !== 'bundle') return hit;
    const entry = this.levelOf(hit.path);
    const wire = nearestWire(hit.bundle, toLocal(entry.transform, point));
    return hit.wires.find((w) => w.wire === wire) ?? hit.wires[0];
  }

  showTip(text, at) {
    this.tip.textContent = text;
    this.tip.style.transform = `translate(${Math.round(at.x + 12)}px, ${Math.round(at.y + 12)}px)`;
    this.tip.style.visibility = 'visible';
  }

  /** The closed composite under the pointer (its address, or null): its pins' labels say where they go inside. */
  hoverBox(address) {
    if (this.hoveredBox === address) return;
    this.hoveredBox = address;
    this.drawLabels();
  }

  hideTip() {
    this.tip.style.visibility = 'hidden';
  }

  doubleClick(event) {
    if (!this.drawn) return;
    // 2026-10-31 (the owner: "double-clicking a chip also changes the selection, so you cannot follow a signal into it"):
    // a double-click never changes the selection; what its first click selected is given back.
    const before = this.lastClick;
    this.lastClick = null;
    if (before && this.secondClick(this.point(event), event.timeStamp, before)) this.select(before.selected);
    // Its first click opened the composite (or closed it, by its ×): what it opened is entered, nothing else happens.
    const last = this.lastToggle;
    this.lastToggle = null;
    if (last && this.secondClick(this.point(event), event.timeStamp, last)) {
      if (last.hit) this.enter(last.hit);
      return;
    }
    const hit = this.hitAt(this.point(event));
    // Edit patch: the Add module browser, adding where the background or an open
    // composite's inside was double-clicked.
    const level = this.editor.editing ? paletteLevel(hit, this.drawn, this.point(event)) : null;
    if (level) {
      this.editor.openPalette(this.point(event), level);
      return;
    }
    // ADR 0037, editable insides: a slot whose content is a project does not open; it says why.
    const closed = hit.kind === 'instance' && hit.node.slot ? insideReason(hit.node.slot) : null;
    if (closed) this.say(`${hit.node.name}: ${closed}`);
    if (hit.kind !== 'instance' || !hit.node.composite) return;
    this.enter(hit);
  }

  /**
   * Composite instance `hit` zoomed into (a double-click, Enter, the
   * menu's Zoom into; ADR 0047 §8): as a click zooms (`openInPlace`). A
   * library composite (its inside unknown) is only focused.
   */
  enter(hit) {
    // Enter on a package zoomed into already frames it again.
    if (this.drawn?.open.has(hit.address)) {
      const framed = this.frameView(hit.address);
      if (framed) {
        this.travel(framed.from, framed.to);
        return;
      }
    }
    if (this.openInPlace(hit)) return;
    const rect = nodeRect(this.drawn, hit.address);
    if (rect) this.setView(focus(this.view, rect, this.viewport, MARGIN_PX));
  }

  /** The person's zoom by `factor` about screen point `at` (null: the centre): the view only, opening and closing nothing (2026-10-22). */
  zoomBy(factor, at = null) {
    this.stopZoom();
    const about = at ?? { x: this.viewport.w / 2, y: this.viewport.h / 2 };
    this.zoomed(factor, about);
    this.setView(zoomAt(this.view, factor, about));
  }

  /** The person zoomed by `factor` about screen point `at`: zooming out leaves the dies it fades out (`leaveFaded`), zooming in opens those it fades in (`openRisen`), at the next frame. */
  zoomed(factor, at) {
    if (factor < 1) {
      this.zoomedOut = true;
      this.zoomedIn = null;
    } else if (factor > 1) {
      this.zoomedIn = at;
      this.zoomedOut = false;
    }
  }

  /**
   * The wheel (`schematic.zoom`): a mouse's wheel and a pinch zoom about
   * the pointer, a trackpad's two-finger scroll pans (the gesture's kind
   * kept, `WheelKinds`); Shift+wheel pans sideways (`schematic.scroll`).
   * The schematic fills its window, so it owns the wheel (ADR 0034);
   * smaller, in a page, it takes it once clicked. A wheel event it takes
   * never scrolls the page (a non-passive listener).
   */
  wheel(event) {
    if (!takesWheel(this, event)) return;
    event.preventDefault();
    const id = wheelCommand('schematic', event)?.id;
    if (id !== 'schematic.zoom' && id !== 'schematic.scroll') return;
    const kind = id === 'schematic.scroll' ? 'sideways' : this.wheelKinds.kind(event, event.timeStamp);
    const next = wheelView(this.view, event, kind, this.point(event));
    if (next === this.view) return;
    this.closeMenu();
    this.stopZoom();
    this.zoomed(next.k / this.view.k, this.point(event));
    this.setView(next);
  }

  /** Whether this board is the Deck's Engine (`plane`); false where it cannot tell (a stub without attributes). */
  onDeck() {
    try {
      return Boolean(this.hasAttribute?.('plane'));
    } catch {
      return false;
    }
  }

  /**
   * The Deck's wheel (`deckWheelView`): over the whole stage, ahead of a
   * face's control; the plane's zoom lock (`zoomLock`, set by the plane)
   * turns a mouse's wheel into a scroll. Not the standalone schematic's.
   */
  deckWheel(event) {
    if (!this.onDeck() || this.editor.holds(event)) return;
    event.preventDefault();
    event.stopPropagation();
    const kind = event.ctrlKey ? 'pinch' : this.wheelKinds.kind(event, event.timeStamp);
    const at = this.point(event);
    const next = deckWheelView(this.view, event, kind, at, { lock: Boolean(this.zoomLock) });
    if (next === this.view) return;
    this.closeMenu();
    this.stopZoom();
    this.zoomed(next.k / this.view.k, at);
    this.setView(next);
  }

  pinch(event, start) {
    event.preventDefault();
    // The Deck's zoom lock: a pinch zooms nothing.
    if (this.zoomLock && this.onDeck()) return;
    if (start) this.pinchScale = 1;
    this.closeMenu();
    const factor = event.scale / (this.pinchScale || 1);
    this.pinchScale = event.scale;
    if (Number.isFinite(factor) && factor > 0) this.zoomBy(factor, this.point(event));
  }

  /** The `schematic` scope's keys (ui/lib/keys.default.js), then Edit patch's (`schematic_edit`). */
  key(event) {
    // The menu's keys are its own (it stops them too): never the selection's Delete or ⌘Z.
    if (event.composedPath().includes(this.menu.list)) return;
    // A key on a slot face's control (a knob's arrows) is the control's.
    if (this.faces?.owns(event)) return;
    const own = event.composedPath()[0] === this;
    const command = keyCommand('schematic', event)?.id;
    // Edit patch is the child scope: its chords come first, but for the
    // built-in Escape order (a trace, an open composite and the selection go
    // before Edit patch is left).
    if (this.editor.editing) {
      const edit = keyCommand('schematic_edit', event)?.id;
      const cascade = edit === 'schematic_edit.leave' && command === 'schematic.back';
      if (edit && !cascade && this.editor.key(event)) return;
    }
    const back = own && command === 'schematic.back' && !this.editor.placing;
    // Escape (`schematic.back`) ends a trace first (ADR 0030 §1), then
    // closes the innermost open composite in place (2026-10-22; a click
    // that opens one also selects it), then lets the selection go (the Add
    // module browser's Escape is the browser's), then leaves Edit patch.
    if (back && this.tracing) {
      event.preventDefault();
      this.endTrace();
      return;
    }
    if (back && this.drawn && breadcrumbs(this.drawn).length > 1) {
      event.preventDefault();
      this.closeInPlace(breadcrumbs(this.drawn).at(-1).path);
      return;
    }
    // Trace the selection (the part selected last; several pins, such as a collapsed group's, together).
    if (own && command === 'schematic.trace') {
      event.preventDefault();
      if (this.selection) this.startTrace(traceTarget(this.selected));
      else this.say(`Trace: select a pin, a wire or a box first, then press ${shownKeys(keymap(), 'schematic.trace') || 'T'}`);
      return;
    }
    if (back && this.selected.length) {
      event.preventDefault();
      this.select([]);
      return;
    }
    // Every instance and connection of the level shown.
    if (own && command === 'schematic.select_all') {
      event.preventDefault();
      this.selectAll();
      return;
    }
    // Edit patch takes its keys first: Escape leaves edit mode before it
    // goes back out of a level.
    if (this.editor.key(event)) return;
    // Keys of the sidebar's sliders and buttons and the bar's are theirs (an
    // event from the shadow tree reaches this listener retargeted to the host).
    if (!own || !command) return;
    // The context menu from the keyboard, for the selection (else the background).
    if (command === 'schematic.context_menu') {
      event.preventDefault();
      this.keyboardMenu();
      return;
    }
    if (command === 'schematic.back') {
      event.preventDefault();
      return;
    }
    // ADR 0047 §5: Plate, X-ray, Board in turn.
    if (command === 'schematic.layer') {
      event.preventDefault();
      this.board.stepLayer();
      return;
    }
    // Out to the top level as its breadcrumb does, every composite closed.
    if (command === 'schematic.top_level') {
      event.preventDefault();
      this.closeMenu();
      this.goTo('');
      return;
    }
    const view = commandView(this.view, command, this.viewport, this.rootBounds());
    if (view && view.k !== this.view.k && command !== 'schematic.fit') {
      event.preventDefault();
      this.closeMenu();
      this.zoomBy(view.k / this.view.k);
      return;
    }
    if (view) {
      // An arrow or a page pans, as a pointer pan: nothing opens or closes.
      event.preventDefault();
      this.closeMenu();
      this.setView(view);
    }
  }

  // The context menu.

  /**
   * The menu of what `event` (a right click, or the keyboard's) is over:
   * `{items, act(id), closed()}` (`schematicMenu`'s items), or null outside
   * the drawing (the bar, the sidebar, a field), whose right clicks are not
   * the schematic's. Signal.app's menu shows the items first; in a browser
   * this element's own does (`ownMenu`). `close()` closes whichever shows
   * them: called when its target goes with a pushed `graph`, and on a
   * scroll or a zoom. Until it closes the target is marked as hovered.
   */
  contextMenu(event, close = null) {
    if (!this.drawn) return null;
    const origin = event.composedPath?.()[0];
    // The keyboard's (`keyboardMenu`), or the system's on the focused element.
    const anchored = this.keyMenu ?? (origin === this ? this.menuAnchor() : null);
    if (!anchored && origin !== this.svg && !this.svg.contains(origin)) return null;
    const point = anchored ? anchored.point : this.point(event);
    const target = { hit: anchored ? anchored.hit : this.singleHit(this.hitAt(point), point), point };
    this.endMenu();
    this.menuState = { target, close };
    this.hoverWire(this.hovered);
    return {
      // What was clicked, for Signal.app's Show in items (ui/app/lib/show-in.js).
      hit: target.hit,
      items: schematicMenu(target.hit, this.menuContext(target.hit, point)),
      act: (id) => {
        if (this.menuState?.target === target) this.endMenu();
        this.focus({ preventScroll: true });
        this.menuAct(id, target);
      },
      closed: () => {
        if (this.menuState?.target === target) this.endMenu();
      },
    };
  }

  /**
   * A right click where no page menu claims the document (Signal.app's
   * does, `claimMenus`, and shows these items as the click reaches it) and
   * nothing took it before: this element's own menu.
   */
  ownMenu(event) {
    if (event.defaultPrevented || menusClaimed(this.ownerDocument)) return;
    const menu = this.contextMenu(event, () => this.menu.close());
    if (!menu) return;
    event.preventDefault();
    this.menu.show(menu.items, { x: event.clientX, y: event.clientY, pick: menu.act, closed: menu.closed, back: this });
  }

  /**
   * ContextMenu or Shift+F10: the menu of the selection (the background
   * without one, or when it is not drawn), at it, by way of a right click
   * on the drawing so that Signal.app's menu takes it as any other.
   */
  keyboardMenu() {
    if (!this.drawn) return;
    const anchored = this.menuAnchor();
    const rect = this.svg.getBoundingClientRect();
    this.keyMenu = anchored;
    try {
      this.svg.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, composed: true, cancelable: true, clientX: rect.left + anchored.point.x, clientY: rect.top + anchored.point.y }));
    } finally {
      this.keyMenu = null;
    }
  }

  /** The selection, where the keyboard's menu opens (`{hit, point}`, the point inside the view), or the background at the centre. */
  menuAnchor() {
    const s = this.selection;
    const level = s && this.partElement(s) ? this.levelOf(s.path) : null;
    const centre = { x: this.viewport.w / 2, y: this.viewport.h / 2 };
    if (!level) return { hit: { kind: 'background', path: '', level: '' }, point: centre };
    let at = centre;
    if (s.kind === 'instance' || s.kind === 'control') at = toScreen(level.transform, { x: s.node.x + s.node.w / 2, y: s.node.y + s.node.h / 2 });
    else if (s.kind === 'port') at = toScreen(level.transform, s.port);
    else if (s.kind === 'wire') at = toScreen(level.transform, s.wire.points[Math.floor(s.wire.points.length / 2)]);
    const point = { x: Math.max(0, Math.min(this.viewport.w, at.x)), y: Math.max(0, Math.min(this.viewport.h, at.y)) };
    return { hit: s, point };
  }

  /** What `schematicMenu` needs of `hit`, opened at `point`. */
  menuContext(hit, point) {
    const context = { editing: this.editor.editing, level: this.currentLevel(), around: aroundReason(this.drawn, hit), shown: shownFrame(this.drawn, hit) };
    // One of several selected: the menu's Delete selected removes them all.
    if (this.selected.length > 1 && has(this.selected, hit)) {
      const plan = deletePlan(this.selected);
      Object.assign(context, { group: this.selected.length, deleted: plan.deleted, tooLarge: tooLargeText(plan) });
    }
    if (hit.kind === 'background') context.addable = Boolean(paletteLevel(hit, this.drawn, point));
    // ADR 0046 §8: Group into slot moves the panel controls selected with the box (a marquee over both), else all of its own.
    if (hit.kind === 'instance') context.groupControls = groupControls(this.selected, hit)?.length ?? null;
    if (hit.kind === 'instance' && hit.node.composite) {
      context.open = this.drawn.open.has(hit.address);
      context.addable = context.open && Boolean(paletteLevel(hit, this.drawn, point));
      // A library composite (its inside not in `graph`) is not opened in place.
      context.opaque = !levelData(this.graph, insideKey(hit.node));
    }
    if (hit.kind === 'port') {
      context.connected = this.portOps(hit).length;
      // Wires of the level's exports reaching it (not edited here).
      const ends = (w) => (hit.port.direction === 'out' ? w.from : w.to);
      context.exported = (this.levelOf(hit.path)?.layout.wires ?? []).filter((w) => w.kind === 'export' && ends(w).node === hit.node.id && ends(w).port === hit.port.name).length;
      // A library composite's box pin: its inside is not in `graph`, so Go inside is off.
      context.opaque = hit.node.kind === 'instance' && Boolean(hit.node.composite) && !levelData(this.graph, insideKey(hit.node));
    }
    // ADR 0037, editable insides: inside a slot, its interface is edited from its frame too; its frame's wires are export ops.
    context.slotInside = isSlotInside(levelData(this.graph, this.currentLevel()));
    return context;
  }

  /** "Disconnect all" on pin `hit`: one op per connection of it at its level. */
  portOps(hit) {
    // A frame's pin has no connection of its own here: only exports reach it.
    if (hit.node.kind !== 'instance') return [];
    return disconnectOps(this.editor.levelGraph(hit.level), hit.node.name, hit.port);
  }

  /** The menu's target let go: no longer marked. */
  endMenu() {
    if (!this.menuState) return;
    this.menuState = null;
    this.hoverWire(this.hovered);
  }

  /** The menu closed by the schematic (a scroll, a zoom, its target gone), whichever menu shows it. */
  closeMenu() {
    const close = this.menuState?.close;
    this.endMenu();
    close?.();
  }

  /** Item `id` of the menu opened on `target` (`{hit, point}`). */
  menuAct(id, { hit, point }) {
    if (id === 'inspect') {
      this.select(hit.kind === 'group' ? hit.ports : [hit]);
      this.revealSide();
    } else if (id === 'trace') this.startTrace(hit);
    else if (id === 'delete-selected') this.deleteSelection();
    else if (id === 'show') {
      if (!this.openInPlace(hit)) this.showChip(hit.address);
    }
    else if (id === 'open') this.openInPlace(hit);
    else if (id === 'close') this.closeInPlace(hit.address);
    else if (id === 'enter') this.enter(hit);
    // A boundary pin's other side (2026-10-20): the frame's pin inside its composite, or its box's pin around it.
    else if (id === 'go-inside') this.reveal({ kind: 'pin', address: hit.address, side: 'frame' });
    else if (id === 'go-outside') this.reveal({ kind: 'pin', address: hit.address, side: 'box' });
    else if (id === 'copy-address') this.copy(hit.kind === 'wire' ? `${hit.from} → ${hit.to}` : hit.address);
    else if (id === 'delete') this.removePart(hit);
    else if (id === 'scale') {
      this.select([hit]);
      this.revealSide();
      this.editor.openScale();
    } else if (id === 'source' || id === 'target') this.goToEnd(hit, id === 'source' ? 'from' : 'to');
    else if (id === 'bound') this.goToBound(hit);
    else if (id === 'disconnect') {
      // Its connections as now known: a push since the menu opened may have taken them.
      const ops = this.portOps(hit);
      if (ops.length) this.editor.write(0, hit.level, ops);
      else this.say(`Nothing to disconnect at ${hit.address}`);
    }
    else if (id === 'add') this.editor.openPalette(point, paletteLevel(hit, this.drawn, point));
    // ADR 0037 §7: the slot items.
    else if (id === 'add-slot') this.editor.openAddSlot(point, paletteLevel(hit, this.drawn, point));
    else if (id === 'slot-load' || id === 'slot-replace') this.editor.openLoad(hit);
    else if (id === 'slot-unload') this.editor.unload(hit);
    else if (id === 'slot-map') this.editor.openMap(hit);
    else if (id === 'slot-interface') this.editor.openInterface(hit);
    else if (id === 'slot-save-template') this.editor.saveTemplate(hit);
    else if (id === 'slot-detach') this.editor.detach(hit);
    else if (id === 'slot-ungroup') this.editor.ungroup(hit);
    else if (id === 'slot-inside') this.enter(hit);
    else if (id === 'slot-interface-inside') this.editor.openInsideInterface();
    else if (id === 'make-interface') this.editor.makeInterface(hit);
    else if (id === 'group-slot') this.editor.groupSlot(hit, groupControls(this.selected, hit));
    else if (id === 'port-edit') this.editor.openInterface(hit, { port: hit.port.name });
    else if (id === 'port-remove' || id === 'port-remove-wires') this.editor.removePort(hit, id === 'port-remove-wires');
    else if (id === 'fit') this.fitTop();
    else if (id === 'reset-layout') this.resetLayout(this.currentLevel());
    else if (id === 'edit') this.editor.setEditing(!this.editor.editing);
  }

  copy(text) {
    const written = navigator.clipboard?.writeText(text);
    if (!written) this.say('Not copied: no clipboard here');
    else written.catch((error) => this.say(`Not copied: ${error.message}`));
  }

  /**
   * End `side` (`from`, `to`) of wire `hit`: its pin selected (an
   * instance's; an export's end on the frame has no card) and the view
   * centred on it, at the same zoom.
   */
  goToEnd(hit, side) {
    const level = this.levelOf(hit.path);
    const end = side === 'to' ? (hit.wire.target ?? hit.wire.to) : hit.wire[side];
    const node = level?.layout.nodes.find((n) => n.id === end.node);
    const port = (side === 'from' ? node?.outs : node?.ins)?.find((p) => p.name === end.port);
    if (!port) return;
    this.select([portHit(level, node, port)]);
    const at = toScreen(level.transform, port);
    this.setView(pan(this.view, this.viewport.w / 2 - at.x, this.viewport.h / 2 - at.y));
  }

  /** A panel control's first bound pin (of a top-level instance): selected and centred, at the same zoom. */
  goToBound(hit) {
    const level = this.levelOf(hit.path);
    const pin = hit.node.binds.find((b) => b.role);
    const node = pin ? level?.layout.nodes.find((n) => n.kind === 'instance' && n.name === pin.instance) : null;
    const port = (pin?.role === 'out' ? node?.outs : node?.ins)?.find((p) => p.name === pin.port);
    if (!port) return;
    this.select([portHit(level, node, port)]);
    const at = toScreen(level.transform, port);
    this.setView(pan(this.view, this.viewport.w / 2 - at.x, this.viewport.h / 2 - at.y));
  }

  resetLayout(level) {
    // ADR 0037, editable insides: a slot's read-only inside has no stored positions; only what was moved here goes.
    if (isPreviewLevel(level)) {
      this.moved.delete(level);
      this.layouts.delete(level);
      this.schedule();
      return;
    }
    const generation = graphGeneration(this.graph);
    const back = resetInverse(this.graph, level);
    const message = named(level === null ? { type: 'schematic.reset' } : { type: 'schematic.reset', level }, generation);
    this.connection?.request?.(message).then(
      () => {
        if (!back.length) return;
        // The way back, until something else is said: the positions written again as they were.
        this.say('Layout reset.');
        const button = html('button', { type: 'button', textContent: 'Put back' });
        button.addEventListener('click', async () => {
          this.say('');
          try {
            for (const move of back) await this.connection.request(named(move, generation));
            this.say('Layout put back');
          } catch (error) {
            this.say(`Not put back: ${error.message}`);
          }
        });
        this.message.append(button);
      },
      (error) => this.say(`Not reset: ${error.message}`),
    );
  }

  // The selection and the sidebar.

  /** `selected` (a list of hits; `[]` none) is the selection, shown in the sidebar and marked. */
  select(selected) {
    this.selected = selected;
    this.showSide();
    this.schedule();
  }

  /** ⌘A: every instance and connection of the level shown (the deepest breadcrumb's). */
  selectAll() {
    if (!this.drawn) return;
    const path = breadcrumbs(this.drawn).at(-1).path;
    this.select(allOf(this.levelOf(path)));
  }

  /**
   * The menu's and the sidebar's Delete (Edit patch) of part `hit`. The
   * open frame whose inside is edited (`shownFrame`, 2026-10-29) is deleted
   * from there, written at its level (`views`), and closed once written,
   * so the view leaves the inside that went. Never the Delete key's: a
   * click on an open frame's empty inside selects the frame, so Backspace
   * there would delete what is being edited (`deleteSelection` refuses it).
   */
  removePart(hit) {
    if (!this.editor.editing || hit?.kind !== 'instance' || !shownFrame(this.drawn, hit)) return this.editor.remove(hit);
    return this.editor.remove(hit, { views: [editLevel(this.drawn).level] }).then((ok) => {
      if (ok) this.closeInPlace(hit.address);
      return ok;
    });
  }

  /**
   * Delete (Edit patch) of the selection, or of a group from the menu: one
   * `patch` per level (`deletePlan`), written one after the other, each
   * once the last is answered; a refused one stops the rest.
   */
  async deleteSelection() {
    if (this.selected.length === 1) {
      this.editor.remove(this.selected[0]);
      return;
    }
    const plan = deletePlan(this.selected);
    // A patch is one message and one undo: one too large is not split, and nothing is written.
    if (plan.tooLarge.length) {
      this.editor.showNotice('Not written', tooLargeText(plan));
      return;
    }
    for (const { level, ops } of plan.patches) if (!(await this.editor.write(0, level, ops))) return;
  }

  // The sidebar.

  buildSide() {
    this.side = html('aside', { className: 'side' });
    this.side.setAttribute('aria-label', 'Selection');
    const head = html('div', { className: 'side-head' });
    this.collapseButton = html('button', { type: 'button', className: 'collapse' });
    this.collapseButton.addEventListener('click', () => {
      this.setCollapsed(!this.hasAttribute('side-collapsed'));
      this.focus({ preventScroll: true });
    });
    this.sideTitle = html('h2', { textContent: 'Selection' });
    head.append(this.collapseButton, this.sideTitle);
    this.sideBody = html('div', { className: 'side-body' });
    this.side.append(head, this.sideBody);
    let collapsed = false;
    try {
      collapsed = globalThis.localStorage?.getItem(SIDE_KEY) === 'collapsed';
    } catch {
      // No storage here (a private window, blocked site data): open.
    }
    this.setCollapsed(collapsed, false);
    return this.side;
  }

  /** The sidebar collapsed to a thin strip, or open; kept for this viewer when `keep`. */
  setCollapsed(collapsed, keep = true) {
    // In the Deck the floating inspector's ‹ closes it.
    if (this.hasAttribute('plane') && collapsed && this.hasAttribute('inspecting')) {
      this.removeAttribute('inspecting');
      return;
    }
    this.toggleAttribute('side-collapsed', collapsed);
    this.collapseButton.textContent = collapsed ? '›' : '‹';
    this.collapseButton.title = collapsed ? 'Show the sidebar' : 'Hide the sidebar';
    this.collapseButton.setAttribute('aria-expanded', String(!collapsed));
    if (!keep) return;
    try {
      globalThis.localStorage?.setItem(SIDE_KEY, collapsed ? 'collapsed' : 'open');
    } catch {
      // Not kept: it opens next time.
    }
  }

  /** The sidebar shown (opened if collapsed) and scrolled to its top: the menu's Inspect. */
  revealSide() {
    if (this.hasAttribute('plane')) this.setAttribute('inspecting', '');
    if (this.hasAttribute('side-collapsed')) this.setCollapsed(false);
    this.sideBody.scrollTop = 0;
  }

  /** What the sidebar's buttons depend on besides the selection: a selected composite open (its Open in place or Close). */
  sideStateKey() {
    if (!this.drawn) return '';
    // The level edited (M2.13-3): a part around it has its edits off, so its buttons follow it opening and closing.
    const edited = this.selected.length ? editLevel(this.drawn).path : '';
    const s = this.selected.length === 1 ? this.selected[0] : null;
    if (s?.kind !== 'instance' || !s.node.composite) return edited;
    return `${edited} ${this.drawn.open.has(s.address)}`;
  }

  /**
   * A `modules` reply (the Add module browser's, or the sidebar's own request):
   * what each type is, for the sidebar's description and group.
   */
  modulesSeen(modules) {
    this.modulesKnown = { info: moduleInfo(modules), project: projectKey(this.graph), asking: null };
    if (this.selected.length === 1 && this.selected[0].kind === 'instance') this.showSide();
  }

  /**
   * The types' descriptions for the sidebar: asked for once per project
   * when a primitive is selected (ADR 0027 §6: a native primitive shows its
   * formula when selected); null until known.
   */
  typeInfo() {
    const known = this.modulesKnown;
    const project = projectKey(this.graph);
    if (known.info && known.project === project) return known.info;
    const want = this.selected.length === 1 && this.selected[0].kind === 'instance' && !this.selected[0].node.composite;
    if (want && known.asking !== project && this.connection?.request) {
      known.asking = project;
      this.connection.request({ type: 'modules' }).then(
        (modules) => {
          if (projectKey(this.graph) === project) this.modulesSeen(modules);
        },
        () => {
          if (this.modulesKnown === known) known.asking = null;
        },
      );
    }
    return known.project === project ? known.info : null;
  }

  /** The sidebar's model of the selection now (ui/lib/schematic-sidebar.js). */
  sideModel() {
    const drawn = this.drawn;
    const crumb = drawn ? breadcrumbs(drawn).at(-1) : { path: '', level: '' };
    return sidebar(this.selected, {
      graph: this.graph,
      description: this.connection?.description,
      types: this.typeInfo(),
      layoutOf: (level) => this.layoutOf(level),
      editing: this.editor.editing,
      shown: { path: crumb.path, level: crumb.level },
      menu: (hit) => (drawn ? this.menuContext(hit, { x: this.viewport.w / 2, y: this.viewport.h / 2 }) : {}),
    });
  }

  /**
   * The sidebar built again for the selection. Its width never changes,
   * whatever it shows; its scroll is kept while it shows the same parts.
   */
  showSide() {
    if (!this.sideBody) return;
    this.stopCardStream();
    const model = this.sideModel();
    this.cardModel = model;
    this.cardRows = [];
    this.sideMeter = null;
    this.sideShownKey = this.sideStateKey();
    const key = this.selected.map(hitKey).join('\n');
    // A Trace section's link keeps the sidebar where it is (the person walks down its tree).
    const scroll = key === this.sideKey || this.keepSideScroll ? this.sideBody.scrollTop : 0;
    this.keepSideScroll = false;
    this.sideKey = key;
    this.sideTitle.textContent = model.kind === 'project' ? 'Project' : model.kind === 'control' ? 'Panel control' : model.kind === 'group' ? (model.pinGroup ? 'Pin group' : 'Selection') : model.kind === 'port' ? 'Pin' : model.kind === 'wire' ? 'Connection' : 'Instance';
    const parts = [...this.traceParts(), html('h3', { textContent: model.title, title: model.title }), html('div', { className: 'subtitle', textContent: model.subtitle })];
    // What a primitive's type is: its rustdoc summary with its formula (ADR 0027 §6).
    if (model.about) parts.push(html('p', { className: 'about', textContent: model.about }));
    if (model.actions?.length) parts.push(this.actionButtons(model.actions));
    if (model.fields.length) {
      const list = html('dl');
      for (const [label, value] of model.fields) list.append(html('dt', { textContent: label }), html('dd', { textContent: value }));
      parts.push(list);
    }
    if (model.kind === 'project') parts.push(...this.legendParts());
    if (model.kind === 'instance') parts.push(...this.pinParts(model));
    if (model.kind === 'wire') parts.push(...this.wireParts(model));
    if (model.kind === 'port') parts.push(...this.portParts(model));
    if (model.kind === 'group') parts.push(...this.groupParts(model));
    if (model.kind === 'control') parts.push(...this.controlParts(model));
    if (model.parameters?.length) {
      parts.push(html('h4', { textContent: model.kind === 'control' ? 'Value' : model.editable ? 'Parameters' : 'Parameters (set in the composite’s file)' }));
      for (const row of model.parameters) parts.push(this.parameterRow(row));
    }
    if (this.selected.length === 1) parts.push(...this.editor.cardParts(this.selected[0]));
    this.sideBody.replaceChildren(...parts);
    this.sideBody.scrollTop = scroll;
    this.refreshCard();
    this.updateCardStream();
    this.applyBars();
  }

  /** The actions' buttons: menu items (`{id, label, disabled, title}`), done on the selection. */
  actionButtons(actions) {
    const row = html('div', { className: 'actions' });
    for (const action of actions) {
      const button = html('button', { type: 'button', textContent: action.label, disabled: Boolean(action.disabled) });
      if (action.title) button.title = action.title;
      button.addEventListener('click', () => this.sideAct(action.id));
      row.append(button);
    }
    return row;
  }

  /** Action `id` of the sidebar, on the selection. */
  sideAct(id) {
    const selected = this.selected;
    this.focus({ preventScroll: true });
    if (id === 'delete-all') this.deleteSelection();
    else if (id === 'copy-addresses') this.copy(addressesText(selected));
    else if (id === 'trace' && selected.length > 1) this.startTrace(traceTarget(selected));
    else if (selected.length === 1) this.menuAct(id, { hit: selected[0], point: { x: this.viewport.w / 2, y: this.viewport.h / 2 } });
    // What the action changed (Open in place, Close) shows at the next frame's check; the rest now.
    this.schedule();
  }

  /** A link that selects `hit` (Shift or ⌘: adds it or takes it out), or plain text when there is nothing to select. */
  link(label, hit) {
    const button = html('button', { type: 'button', className: 'link', textContent: label, disabled: !hit });
    if (hit) {
      button.title = `Select ${label}`;
      button.addEventListener('click', (event) => {
        this.focus({ preventScroll: true });
        this.select(event.shiftKey || event.metaKey || (!MAC && event.ctrlKey) ? toggled(this.selected, hit) : [hit]);
      });
    }
    return button;
  }

  legendParts() {
    const list = html('div', { className: 'legend' });
    for (const entry of LEGEND) {
      const swatch = el('svg', { viewBox: '0 0 28 10', 'aria-hidden': 'true' });
      if (entry.swatch.startsWith('wire')) swatch.append(el('path', { class: entry.swatch, d: 'M1 5 C 10 5, 18 5, 27 5' }));
      else swatch.append(el('circle', { class: entry.swatch, cx: 14, cy: 5, r: 3.5 }));
      list.append(swatch, html('span', { textContent: entry.label }));
    }
    return [html('h4', { textContent: 'Legend' }), list, html('div', { className: 'subtitle', textContent: SELECT_HELP })];
  }

  /** A connection's line: the wire (a link), its other end (a link), and in Edit patch its removal. */
  connectionItem(c, level) {
    const item = html('li');
    const what = html('span');
    // In the signal's direction: an output's wire, then the pin it reaches
    // (`→ wire /echo.in`); an input's source, then its wire (`/melody.hz wire →`).
    const out = c.wire.label.startsWith('→');
    const wire = this.link(out ? '→ wire' : 'wire →', c.wire.hit);
    wire.title = `Select the wire ${c.wire.hit.from} → ${c.wire.hit.to}`;
    const end = this.link(c.end.label, c.end.hit);
    if (out) what.append(wire, ' ', end);
    else what.append(end, ' ', wire);
    item.append(what);
    if (this.editor.editing && c.removable) {
      // Around the innermost open composite (M2.13-3): shown, off, its title saying why.
      const around = this.drawn && level !== editLevel(this.drawn).level ? aroundReason(this.drawn, c.wire.hit) : null;
      const remove = html('button', { type: 'button', className: 'remove', textContent: '×', title: around ?? 'Remove this connection', disabled: Boolean(around) });
      remove.addEventListener('click', () => {
        this.focus({ preventScroll: true });
        const { from, to } = c.wire.hit.wire.written;
        this.editor.write(0, level, [removeConnection(from, to)]);
      });
      item.append(remove);
    } else item.append(html('span'));
    return item;
  }

  pinParts(model) {
    const parts = [html('h4', { textContent: 'Pins' })];
    for (const pin of model.pins) {
      const row = html('div', { className: 'pinrow' });
      const dot = html('span', { className: ['dot', pin.shape, pin.connected ? 'connected' : ''].filter(Boolean).join(' ') });
      const what = html('span', { className: 'what', textContent: [pin.role === 'parameter' ? 'param' : pin.direction, pin.kind, pin.rate == null ? null : `÷${pin.rate}`].filter(Boolean).join(' · ') });
      row.append(dot, this.link(pin.name, pin.hit), what);
      parts.push(row);
      if (pin.connections.length) {
        const wires = html('ul', { className: 'wires' });
        for (const c of pin.connections) wires.append(this.connectionItem(c, pin.hit.level));
        parts.push(wires);
      }
    }
    return parts;
  }

  wireParts(model) {
    const list = html('dl');
    for (const end of model.links) {
      const dd = html('dd');
      dd.append(this.link(end.label, end.hit));
      list.append(html('dt', { textContent: end.name }), dd);
    }
    return [html('h4', { textContent: 'Ends' }), list];
  }

  portParts(model) {
    const parts = [];
    if (model.meter) {
      // Fixed size whatever its state: only the fill's scale and the word change.
      const row = html('div', { className: 'meter-row' });
      const track = html('div', { className: 'meter-track' });
      const fill = html('div', { className: 'meter-fill' });
      track.append(fill);
      const state = html('span', { className: 'meter-state' });
      row.append(track, state);
      this.sideMeter = { address: this.selected[0].address, fill, state, shown: null };
      parts.push(html('h4', { textContent: 'Level' }), row);
    }
    parts.push(html('h4', { textContent: `Connections (${model.connections.length})` }));
    if (model.connections.length) {
      const list = html('ul', { className: 'wires' });
      for (const c of model.connections) list.append(this.connectionItem(c, this.selected[0].level));
      parts.push(list);
    } else parts.push(html('div', { className: 'subtitle', textContent: 'none' }));
    // A boundary pin's other side (2026-10-20): each a link that goes there (into the composite, or back out).
    const across = model.across;
    if (across) {
      parts.push(html('h4', { textContent: `${across.title} (${across.items.length})` }));
      if (across.items.length) {
        const list = html('ul', { className: 'wires across' });
        for (const item of across.items) {
          const li = html('li');
          li.append(this.revealLink(item.label, item.reveal));
          list.append(li);
        }
        parts.push(list);
      } else parts.push(html('div', { className: 'subtitle', textContent: across.empty }));
    }
    return parts;
  }

  /** A panel control's binds (links to the pins), the wires drawn into its input, and its properties' fields. */
  controlParts(model) {
    const parts = [html('h4', { textContent: 'Binds' })];
    const list = html('ul', { className: 'wires' });
    for (const bind of model.binds) {
      const item = html('li');
      const what = html('span');
      what.append(`${bind.role} `, this.link(bind.label, bind.hit));
      item.append(what, html('span'));
      list.append(item);
    }
    parts.push(list);
    // A control that sets something: what else drives it, drawn into its input (an automated fader's).
    if (model.binds.some((b) => b.role === 'sets')) {
      parts.push(html('h4', { textContent: `Into its input (${model.connections.length})` }));
      if (model.connections.length) {
        const wires = html('ul', { className: 'wires' });
        for (const c of model.connections) wires.append(this.connectionItem(c, this.selected[0].level));
        parts.push(wires);
      } else parts.push(html('div', { className: 'subtitle', textContent: 'nothing: the control alone sets it' }));
    }
    const node = this.selected[0]?.node;
    if (node?.kind === 'control') parts.push(...this.controlProperties.parts(node));
    return parts;
  }

  groupParts(model) {
    const parts = model.notes.map((text) => html('div', { className: 'note', textContent: text }));
    parts.push(html('h4', { textContent: 'Members' }));
    const list = html('ul');
    for (const member of model.members) {
      const item = html('li');
      item.append(this.link(member.label, member.hit));
      list.append(item);
    }
    if (model.more) list.append(html('li', { className: 'subtitle', textContent: `and ${model.more} more` }));
    parts.push(list);
    if (model.counts.instance) parts.push(html('div', { className: 'subtitle', textContent: 'Drag one of the boxes to move those of its level together.' }));
    return parts;
  }

  parameterRow(row) {
    const box = html('div', { className: 'row' });
    const name = html('span', { textContent: row.name, title: row.address });
    const base = html('span', { className: 'readout', title: 'base' });
    const effective = html('span', { className: 'readout', title: 'effective' });
    const mark = html('span', { className: 'mark', textContent: '•', title: 'unsaved' });
    box.append(name, base, effective, mark);
    const shown = { row, base, effective, mark, input: null };
    if (row.editable) {
      // ADR 0043: a discrete parameter is a selector of its named values.
      const input = isDiscrete(row) ? html('select', {}) : html('input', { type: 'range', min: row.min, max: row.max, step: (row.max - row.min) / 1000 || 'any' });
      // ADR 0034: every control has a name a screen reader says.
      input.setAttribute('aria-label', row.name);
      if (isDiscrete(row)) for (const option of selectOptions(row.values)) input.append(html('option', { value: option.value, textContent: option.label, title: option.title }));
      input.dataset.address = row.address;
      input.dataset.label = row.name;
      input.addEventListener('input', () => this.send(dragMessage(row.address, Number(input.value))));
      input.addEventListener('change', () => this.send(releaseMessage(row.address, Number(input.value))));
      input.addEventListener('dblclick', () => this.send(resetMessage(row.address)));
      // A typed value (docs/ui-controls.md "Value entry"): a double-click on
      // the base, or Enter on the slider; sent as a release is, the clamp's
      // reason on the message line.
      shown.entry = new ValueEntry(base, {
        spec: () => ({ unit: row.unit, range: { min: row.min, max: row.max }, taper: row.taper, kind: row.kind }),
        value: () => shown.value,
        apply: (value) => {
          shown.value = value;
          input.value = isDiscrete(row) ? selectValue(row.values, value, row.snap) : String(value);
          this.send(dragMessage(row.address, value));
          this.send(releaseMessage(row.address, value));
        },
        note: (text) => {
          if (text) this.say(text);
          else if (this.message.textContent === shown.notice) this.say('');
          shown.notice = text;
        },
        closed: () => this.refreshCard(),
        focus: () => input.focus({ preventScroll: true }),
      });
      input.addEventListener('keydown', (event) => {
        if (event.key === 'Enter' && shown.entry.open()) event.preventDefault();
      });
      box.append(input);
      shown.input = input;
    }
    this.cardRows.push(shown);
    return box;
  }

  send(message) {
    this.connection?.request?.(message).catch((error) => this.say(error.message));
  }

  /** The card's values, in place: same boxes, same widths; the panel controls' with them. */
  refreshCard() {
    this.updateControls();
    for (const shown of this.cardRows) {
      const values = rowValues(shown.row, this.cardValues, this.connection?.unsaved, this.connection?.description);
      shown.value = values.base;
      const text = (v) => (isDiscrete(shown.row) ? valueLabel(shown.row.values, v, shown.row.snap) : formatFixed(v, shown.row.unit));
      if (!shown.entry?.isOpen) shown.base.textContent = text(values.base);
      shown.effective.textContent = text(values.effective);
      shown.mark.classList.toggle('on', Boolean(values.unsaved));
      if (shown.input && document.activeElement !== shown.input && this.shadowRoot.activeElement !== shown.input && Number.isFinite(values.base)) {
        shown.input.value = isDiscrete(shown.row) ? selectValue(shown.row.values, values.base, shown.row.snap) : String(values.base);
      }
    }
  }

  updateCardStream() {
    const stream = this.active ? cardStream(this.cardModel) : null;
    const key = stream ? JSON.stringify(stream) : null;
    if (key === this.cardKey) return;
    this.stopCardStream();
    if (!stream || !this.connection) return;
    this.cardKey = key;
    this.cardStop = this.connection.subscribe(stream, (frame) => {
      stream.addresses.forEach((address, i) => {
        const v = frame.values?.[i];
        if (v) this.cardValues.set(address, v);
      });
      this.refreshCard();
    });
  }

  stopCardStream() {
    this.cardStop?.();
    this.cardStop = null;
    this.cardKey = null;
    this.cardValues.clear();
  }

  // The trace (ADR 0030 §1).

  /** A trace of `hit` (a pin, a frame's pin, a wire, a box) in `direction` (the last trace's, else both): highlighted, badged, in the sidebar. */
  startTrace(hit, direction = this.traceDirectionLast ?? 'both', depth = this.traceDepthLast ?? 'through') {
    const start = startOf(hit);
    const result = start && this.graph ? trace(this.graph, start, direction, { depth }) : null;
    if (!result) {
      this.say('Nothing to trace there');
      return;
    }
    this.setTrace({ start, direction, depth, result });
    this.revealSide();
  }

  setTrace(tracing) {
    this.tracing = tracing ? { ...tracing, badges: new Map(), resolver: resolver(this.graph) } : null;
    if (tracing) {
      this.traceDirectionLast = tracing.direction;
      this.traceDepthLast = tracing.depth;
    }
    this.traceVersion += 1;
    this.showSide();
    this.schedule();
  }

  /** The trace's direction changed (the sidebar's toggle). */
  traceDirection(direction) {
    const t = this.tracing;
    if (!t || t.direction === direction) return;
    this.setTrace({ ...t, direction, result: trace(this.graph, t.start, direction, { depth: t.depth }) });
  }

  /** The trace's depth changed (the sidebar's toggle, M2.13-2): to the next module, or through modules. */
  traceDepth(depth) {
    const t = this.tracing;
    if (!t || t.depth === depth) return;
    this.setTrace({ ...t, depth, result: trace(this.graph, t.start, t.direction, { depth }) });
  }

  /** The trace computed again on a new `graph` (its start found by name); ended, and said, when its start went. */
  retrace() {
    const t = this.tracing;
    const result = trace(this.graph, t.start, t.direction, { depth: t.depth });
    if (!result) {
      this.say(`Trace ended: ${t.result.label} is no longer in the project`);
      this.tracing = null;
      this.traceVersion += 1;
      return;
    }
    this.tracing = { ...t, result, badges: new Map(), resolver: resolver(this.graph) };
    this.traceVersion += 1;
  }

  endTrace() {
    if (!this.tracing) return;
    this.setTrace(null);
  }

  /**
   * The trace on the elements drawn: `traced` on its wires, pins and boxes
   * (each level's written again only when its elements or the trace
   * changed; a pan writes nothing), `tracing` on the SVG, and the badges.
   */
  applyTrace() {
    const result = this.tracing?.result ?? null;
    this.svg.classList.toggle('tracing', Boolean(result));
    for (const [path, drawn] of this.groups) {
      if (drawn.tracedFor?.version === this.traceVersion && drawn.tracedFor.shown === drawn.shown) continue;
      drawn.tracedFor = { version: this.traceVersion, shown: drawn.shown };
      const wires = result?.wires.get(path);
      // A bundle stays as it is: its traced wires are drawn on their own above it.
      for (const { item, el: wire } of drawn.wireCache.values()) if (item.kind !== 'bundle') wire.classList.toggle('traced', Boolean(wires?.has(wireKey(item.written))));
      // The links across an open composite's edge: traced with their port.
      for (const link of drawn.links.children) link.classList.toggle('traced', Boolean(result?.pins.has(link.dataset.address)));
      for (const { item, el: group } of drawn.nodeCache.values()) {
        let any = false;
        for (const pin of group.querySelectorAll('.pin')) {
          // A collapsed group's pin is traced when any of its members is.
          const on = Boolean(result && (pin.dataset.members ? pin.dataset.members.split(' ').some((a) => result.pins.has(a)) : result.pins.has(pin.dataset.address)));
          pin.classList.toggle('traced', on);
          any ||= on;
        }
        const instance = item.kind === 'instance' && Boolean(result?.instances.has(`${path}/${item.name}`));
        group.classList.toggle('traced', instance || any);
      }
    }
    this.drawLabels();
  }

  /** A trace's summary for composite pin `address` on `side` (`inside`, `outside`), cached per trace. */
  badgeFor(address, side) {
    const t = this.tracing;
    const key = `${side} ${address}`;
    if (!t.badges.has(key)) {
      const answer = behind(this.graph, address, side, t.resolver);
      t.badges.set(key, answer ? badgeText(answer, address, side) : null);
    }
    return t.badges.get(key);
  }

  /**
   * The label of a boundary pin (M2.13-2): its name; on a frame's pin
   * (`box` false) where it connects outside, always; on a closed
   * composite's (`box`) where it goes inside, when `inside` (the box
   * hovered) or traced; and a traced pin's trace summary after its note,
   * never instead of it.
   */
  pinLabel(box, address, name, inside) {
    const side = box ? 'inside' : 'outside';
    const traced = Boolean(this.tracing?.result?.pins.has(address));
    let note = null;
    if (!box || inside || traced) {
      const key = `${side} ${address}`;
      if (!this.notes.has(key)) this.notes.set(key, (box ? insideNote : outsideNote)(this.graph, address, this.noteResolver));
      note = this.notes.get(key);
    }
    return pinText(name, note, traced ? this.badgeFor(address, side) : null);
  }

  /**
   * The port labels of the closed composites' boxes and of the frames, the
   * boxes' summaries and the bundles' counts (M2.13-2), for every level
   * drawn: in each level's own units, in its group, so they scale with the
   * drawing like its boxes (2026-10-20, the owner's "everything should zoom
   * nicely"). What they say goes by size (`labelDetail`): every pin, else
   * the groups, else a summary; a note where a pin connects from NOTE_PX;
   * a text smaller than READ_PX on screen is hidden, never kept at a size.
   * A level's labels are built again only when what they say changes; a
   * zoom shows or hides each size of text (its group) and moves nothing.
   */
  drawLabels() {
    // Widths measured in the labels' own font, once per text (canvas measureText), so a label always holds its text.
    if (!this.labelFont) {
      const family = getComputedStyle(this.svg).fontFamily;
      const context = document.createElement('canvas').getContext('2d');
      if (family && context) {
        this.labelFont = `${LABEL_PX}px ${family}`;
        context.font = this.labelFont;
        setMeasure((text) => context.measureText(text).width);
      }
    }
    if (!this.drawn || !this.graph) return;
    for (const level of this.drawn.levels) {
      const drawn = this.groups.get(level.path);
      if (!drawn || !drawn.baked || drawn.layout !== level.layout) continue;
      this.levelLabels(level, drawn);
    }
  }

  /** The labels of `level` (a scene entry) in its group `drawn`: built when what they say changed, each size shown or hidden by the zoom. */
  levelLabels(level, drawn) {
    const k = level.transform.k;
    let detail = labelDetail(k);
    // A box dragged: its level's pins are each drawn, so each is named.
    if (detail === 'groups' && !level.collapsed) detail = 'pins';
    const notes = detail === 'pins' && notesAt(k);
    const hovered = this.hoveredBox && parentPath(this.hoveredBox) === level.path ? this.hoveredBox : null;
    const counts = countsShown(k) ? level.bundles : null;
    const key = [detail, notes, level.collapsed, level.openKey, this.traceVersion, hovered, drawn.baked, level.layout, counts];
    if (!drawn.labelKey || key.some((v, i) => v !== drawn.labelKey[i])) {
      drawn.labelKey = key;
      drawn.labelBoxes = this.labelBoxes(level, { detail, notes, hovered });
      drawn.sidesKey = null;
    }
    // A frame's names kept in the drawing area (2026-10-22: at deep zoom they went past its left edge, by the sidebar): placed again only when a side turns.
    const corner = toLocal(level.transform, { x: 0, y: 0 });
    const far = toLocal(level.transform, { x: this.viewport.w, y: this.viewport.h });
    const viewport = { x: corner.x, y: corner.y, w: far.x - corner.x, h: far.y - corner.y };
    const sides = frameSides(drawn.labelBoxes.boxes, detail, viewport);
    if (sides !== drawn.sidesKey) {
      drawn.sidesKey = sides;
      this.buildLabels(level, drawn, { detail, counts, viewport });
    }
    for (const g of drawn.sizes) {
      const px = Number(g.dataset.size) * k;
      const display = px >= READ_PX && !(g.dataset.outward && px > OUTWARD_MAX_PX) ? '' : 'none';
      if (g.style.display !== display) g.style.display = display;
    }
  }

  /** The boxes whose pins `level`'s labels name (`placeLabels`'), and each one's pins' addresses: `{boxes, addresses}`. */
  labelBoxes(level, { detail, notes, hovered }) {
    const boxes = [];
    const addresses = [];
    for (const node of level.layout.nodes) {
      // A panel control names its own pins (`controlElement`).
      if (node.kind === 'control') continue;
      const frame = node.kind !== 'instance';
      const instance = `${level.path}/${node.name}`;
      if (frame ? !level.path : !node.composite) continue;
      // An open composite's box keeps its pins named, outside its edge (its inside drawn in it, its frame named there too).
      const open = !frame && this.drawn.open.has(instance);
      if (open && detail === 'summary') continue;
      const at = (p) => ({ name: p.name, x: p.x, y: p.y });
      // A chip's top pins (ADR 0047 §7) are named in their tooltips, not beside them: the labels lay out side pins.
      const side = (p) => p.side !== 'top';
      const box = { kind: frame ? node.kind : 'instance', id: node.id, name: node.name, rect: { x: node.x, y: node.y, w: node.w, h: node.h }, ins: node.ins.filter(side).map(at), outs: node.outs.map(at), texts: new Map(), header: HEADER, outward: open };
      // Its port groups (M2.13-2): a box's collapse with the level; a frame's (the same groups) are named as runs.
      if (node.groups && !node.topOrder) {
        box.groups = node.groups;
        box.collapsed = level.collapsed;
      } else if (frame) box.groups = this.frameGroups(level.level, node);
      const pinAddress = (name) => (frame ? `${level.path}.${name}` : `${instance}.${name}`);
      for (const p of [...node.ins, ...node.outs]) box.texts.set(p.name, notes && !open ? this.pinLabel(!frame, pinAddress(p.name), p.name, hovered === instance) : p.name);
      boxes.push(box);
      addresses.push(pinAddress);
    }
    return { boxes, addresses };
  }

  /** `level`'s labels (its boxes' as `labelBoxes` gave them, a frame's kept in `viewport`, the level's units) drawn in its group `drawn`. */
  buildLabels(level, drawn, { detail, counts, viewport }) {
    const baked = drawn.baked;
    const m = baked.m;
    const { boxes, addresses } = drawn.labelBoxes;
    const labels = levelLabels(boxes, detail, viewport);
    // A bundle's count (M2.13-2): along its curve where no other label is, else moved off it, never left out.
    if (counts) {
      const list = counts.filter((item) => item.kind === 'bundle').map((item) => ({ text: String(item.count), at: countPlaces(item) }));
      labels.push(...levelCounts(labels, list, COUNT_UNITS));
    }
    const pins = this.tracing?.result?.pins;
    const bySize = new Map();
    // A box's labels in a group of their own (per size), by its node's id, so a drag moves them with it (ui/lib/schematic-drag.js).
    const owned = ownedLabels();
    for (const label of labels) {
      const shown = label.shown ?? label.text;
      if (!shown) continue;
      const f = label.scale ?? 1;
      const size = LABEL_PX * f;
      const outward = Boolean(boxes[label.pins[0]?.box]?.outward);
      const group = `${size}${outward ? ' outward' : ''}`;
      let sized = bySize.get(group);
      if (!sized) {
        sized = el('g', { 'data-size': size, ...(outward ? { 'data-outward': '1' } : {}) });
        bySize.set(group, sized);
      }
      const g = owned.group(sized, group, labelOwners(boxes, label), () => el('g'));
      const one = label.pins.length === 1 ? label.pins[0] : null;
      const traced = Boolean(pins && label.pins.some((p) => pins.has(addresses[p.box](p.name))));
      const noted = Boolean(one && label.text !== one.name);
      const kind = label.count ? 'count' : `${label.align}${traced ? ' traced' : ''}${noted ? ' noted' : ''}`;
      if (label.count || label.align === 'centre' || traced || noted) {
        const r = bakedRect(baked, { x: label.x0, y: label.y0, w: label.x1 - label.x0, h: label.y1 - label.y0 });
        if (r) g.append(el('rect', { class: `lbg ${kind}`, ...r, rx: (label.count ? 6 : 4) * f * m }));
      }
      const pad = 3 * f;
      const x = label.align === 'left' ? label.x0 + pad : label.align === 'right' ? label.x1 - pad : (label.x0 + label.x1) / 2;
      const anchor = label.align === 'left' ? 'start' : label.align === 'right' ? 'end' : 'middle';
      shown.split('\n').forEach((line, i) => {
        const at = bakedPoint(baked, { x, y: label.y0 + PITCH_PX * f * (i + 0.5) + 0.34 * size });
        // A halo of the background's colour around its letters (as wide as the text is large), so a label reads over wires.
        const text = el('text', { class: `lbl ${kind}`, x: at.x, y: at.y, 'font-size': size * m, 'stroke-width': 0.3 * size * m, 'text-anchor': anchor }, line);
        if (shown !== label.text && i === 0) text.append(el('title', {}, label.text));
        g.append(text);
      });
    }
    drawn.sizes = [...bySize.values()];
    drawn.labelCache = owned.cache;
    drawn.labels.replaceChildren(...drawn.sizes);
  }

  /** A frame's pins in its composite's groups (as its box outside, `portGroups`), per level layout. */
  frameGroups(module, node) {
    this.frameGroupsOf ??= new WeakMap();
    let groups = this.frameGroupsOf.get(node);
    if (!groups) {
      const facts = exportFacts(this.graph?.composites?.[module] ?? null);
      groups = { ins: portGroups(node.ins, facts), outs: portGroups(node.outs, facts) };
      this.frameGroupsOf.set(node, groups);
    }
    return groups;
  }

  /**
   * The links across the edge of the composite whose inside `level` is,
   * open in place (2026-10-20, `boundaryLinks`): from each of its box's
   * pins to its frame's pin of the same port, coloured as the port, traced
   * with it. None for the top level.
   */
  linkElements(level, baked) {
    const parent = level.parent;
    if (!parent) return [];
    const name = level.path.slice(level.path.lastIndexOf('/') + 1);
    const node = parent.layout.nodes.find((n) => n.kind === 'instance' && n.name === name);
    const anchors = parent.collapsed && node?.groups ? groupAnchors(node) : null;
    return boundaryLinks(node, level.layout, anchors).map((l) => {
      const dx = Math.max(Math.abs(l.to.x - l.from.x) / 2, 1);
      const c1 = { x: l.from.x + dx, y: l.from.y };
      const c2 = { x: l.to.x - dx, y: l.to.y };
      const points = [];
      for (let i = 0; i <= 16; i++) {
        const t = i / 16;
        const u = 1 - t;
        points.push({
          x: u * u * u * l.from.x + 3 * u * u * t * c1.x + 3 * u * t * t * c2.x + t * t * t * l.to.x,
          y: u * u * u * l.from.y + 3 * u * u * t * c1.y + 3 * u * t * t * c2.y + t * t * t * l.to.y,
        });
      }
      return el('path', { class: `wire link ${l.shape}`, d: bakedPath(baked, points), 'data-address': `${level.path}.${l.name}` });
    });
  }

  /** The sidebar's Trace section (above the selection's), or nothing without a trace. */
  traceParts() {
    const model = traceSection(this.tracing?.result ?? null, this.graph);
    if (!model) return [];
    const box = html('section', { className: 'trace' });
    box.setAttribute('aria-label', 'Trace');
    const head = html('div', { className: 'trace-head' });
    const end = html('button', { type: 'button', textContent: '×', title: 'End the trace (Escape)' });
    end.addEventListener('click', () => {
      this.focus({ preventScroll: true });
      this.endTrace();
    });
    head.append(html('h3', { textContent: `Trace: ${model.title}`, title: model.title }), end);
    const toggle = html('div', { className: 'toggle' });
    toggle.setAttribute('role', 'group');
    toggle.setAttribute('aria-label', 'Direction');
    for (const d of model.directions) {
      const button = html('button', { type: 'button', textContent: d.label, title: d.title });
      button.setAttribute('aria-pressed', String(d.on));
      button.addEventListener('click', () => {
        this.focus({ preventScroll: true });
        this.traceDirection(d.id);
      });
      toggle.append(button);
    }
    const depths = html('div', { className: 'toggle' });
    depths.setAttribute('role', 'group');
    depths.setAttribute('aria-label', 'Depth');
    for (const d of model.depths) {
      const button = html('button', { type: 'button', textContent: d.label, title: d.title });
      button.setAttribute('aria-pressed', String(d.on));
      button.addEventListener('click', () => {
        this.focus({ preventScroll: true });
        this.traceDepth(d.id);
      });
      depths.append(button);
    }
    box.append(head, html('div', { className: 'subtitle', textContent: model.subtitle }), toggle, depths);
    for (const note of model.notes) box.append(html('div', { className: 'note', textContent: note }));
    for (const side of model.sides) {
      box.append(html('h4', { textContent: `${side.title} (${side.counted ?? side.count})` }));
      if (!side.endpoints.length) box.append(html('div', { className: 'subtitle', textContent: side.empty }));
      for (const e of side.endpoints) {
        const row = html('div', { className: e.open ? 'end open' : 'end' });
        row.append(this.revealLink(e.label, e.reveal), html('span', { className: 'what', textContent: e.note }));
        box.append(row);
      }
    }
    box.append(html('h4', { textContent: 'By level' }));
    for (const level of model.levels) {
      // A long trace's levels start collapsed, but the start's (M2.13-2).
      const details = html('details', { open: !level.collapsed });
      const summary = html('summary');
      summary.append(this.revealLink(level.label, level.reveal), html('span', { className: 'count', textContent: level.count }));
      details.append(summary);
      const list = html('ul', { className: 'tree' });
      for (const inst of level.children) {
        const item = html('li');
        item.append(this.revealLink(inst.label, inst.reveal), html('span', { className: 'count', textContent: inst.note ?? '' }));
        const pins = html('ul', { className: 'tree' });
        for (const pin of inst.children) {
          const li = html('li');
          // The signal's path (2026-10-21): it leaves an output `label →` and enters an input `→ label`.
          const link = this.revealLink(pin.direction === 'out' ? `${pin.label} →` : `→ ${pin.label}`, pin.reveal);
          link.classList.add(`role-${pin.role}`);
          li.append(link);
          pins.append(li);
        }
        item.append(pins);
        list.append(item);
      }
      details.append(list);
      box.append(details);
    }
    return [box];
  }

  /** A link that reveals `target` (a Trace section node's `reveal`). */
  revealLink(label, target) {
    const button = html('button', { type: 'button', className: 'link', textContent: label, title: `Show ${label}` });
    button.addEventListener('click', () => {
      this.focus({ preventScroll: true });
      this.reveal(target);
    });
    return button;
  }

  /**
   * `target` (`{kind: 'level' | 'instance' | 'pin', path | address}`) shown:
   * the composites on its way opened (as a double-click opens them), the
   * view in its level's coordinates around it, and an instance or a pin
   * selected. A pin of the composite whose inside is shown is shown as its
   * frame's pin there; any other at the level of its box.
   */
  reveal(target) {
    if (!this.graph) return;
    const shown = this.drawn ? breadcrumbs(this.drawn).at(-1).path : '';
    let path;
    let pick = null;
    if (target.kind === 'level') path = target.path;
    else if (target.kind === 'instance') {
      path = parentPath(target.address);
      pick = { name: target.address.slice(target.address.lastIndexOf('/') + 1) };
    } else {
      const at = splitAddress(target.address);
      if (!at) return;
      // `side` (Go inside, Go outside): a composite's port as its frame's pin inside it, or as its box's pin around it.
      const inside = target.side ? target.side === 'frame' : at.instance === shown && shown !== '';
      // Going outside closes what a double-click or a reveal held open there, so its box's pins show.
      if (target.side === 'box') this.pinned = unpin(this.pinned, at.instance);
      path = inside ? at.instance : parentPath(at.instance);
      pick = inside ? { frame: true, port: at.port } : { name: at.instance.slice(at.instance.lastIndexOf('/') + 1), port: at.port };
    }
    const links = chain((level) => this.layoutOf(level), path);
    if (!links) {
      this.say(`Cannot show ${target.address ?? target.path}: its level is not drawn`);
      return;
    }
    const entry = links.at(-1);
    // Every composite on the way stays open (Escape or a breadcrumb closes
    // them); those an earlier reveal opened off this way close.
    const way = new Set(links.slice(1).map((link) => link.path));
    for (const path of this.revealPinned ?? []) if (!way.has(path)) this.pinned.delete(path);
    this.revealPinned = new Set([...way].filter((path) => !this.pinned.has(path) || this.revealPinned?.has(path)));
    for (const path of way) this.pinned = pinOne(this.pinned, path);
    let rect = entry.layout.bounds;
    let hit = null;
    if (pick) {
      const node = entry.layout.nodes.find((n) => (pick.frame ? n.kind !== 'instance' && [...n.ins, ...n.outs].some((p) => p.name === pick.port) : n.kind === 'instance' && n.name === pick.name));
      if (node) {
        const pin = pick.port ? [...node.ins, ...node.outs].find((p) => p.name === pick.port) : null;
        hit = pin ? portHit(entry, node, pin) : pick.port ? null : instanceHit(entry, node);
        // Around the pin, or the box, at a readable size (pins about 20 px
        // apart, so their badges read): a few boxes' room on each side.
        const w = Math.max(node.w * 5, 800);
        const h = pin ? 440 : Math.max(node.h * 1.3, 440);
        const c = pin ?? { x: node.x + node.w / 2, y: node.y + node.h / 2 };
        rect = { x: c.x - w / 2, y: c.y - h / 2, w, h };
      }
    }
    const view = fit(rect, this.viewport, MARGIN_PX);
    this.view = { ...view, path };
    this.keepSideScroll = true;
    if (hit) this.select([hit]);
    else this.schedule();
  }

  /**
   * Whether `address` (an instance's, a pin's or a parameter's) can be
   * shown: its level reached through composites of `graph` (not inside a
   * library composite), its box there, and its pin.
   */
  revealable(address) {
    if (!this.graph || !address) return false;
    const at = splitAddress(address);
    const instance = at ? at.instance : address;
    const links = chain((level) => this.layoutOf(level), parentPath(instance));
    const node = links?.at(-1).layout.nodes.find((n) => n.kind === 'instance' && n.name === instance.slice(instance.lastIndexOf('/') + 1));
    if (!node) return false;
    return !at || [...node.ins, ...node.outs].some((p) => p.name === at.port);
  }

  /**
   * Show in Schematic (Signal.app's context menu, 2026-10-29): `subject`
   * (`{kind: 'instance' | 'pin', address}` or `{kind: 'wire', from, to}`)
   * revealed (`reveal`) and selected with its wires (a pin's connections at
   * its level; a wire's two ends), then flashed. Returns whether it was found.
   */
  revealAddress(subject) {
    const wire = subject?.kind === 'wire';
    const start = wire ? [subject.from, subject.to].find((a) => this.revealable(a)) : subject?.address;
    if (!start || !this.revealable(start)) return false;
    const pin = Boolean(splitAddress(start));
    // Its tab just shown: the drawing area's size now, not the hidden tab's 0×0.
    this.measure();
    this.reveal({ kind: pin ? 'pin' : 'instance', address: start });
    const hit = this.selected.length === 1 ? this.selected[0] : null;
    if (!hit) return false;
    if (hit.kind === 'port') {
      const entry = { path: hit.path, level: hit.level };
      const layout = this.layoutOf(hit.level);
      const wires = (layout?.wires ?? []).map((w) => wireHit(entry, w)).filter((w) => (wire ? w.from === subject.from && w.to === subject.to : w.from === hit.address || w.to === hit.address));
      const ends = [];
      if (wire && wires.length) {
        for (const side of ['from', 'to']) {
          const end = wires[0].wire[side];
          const node = layout.nodes.find((n) => n.id === end.node);
          const port = (side === 'from' ? node?.outs : node?.ins)?.find((p) => p.name === end.port);
          if (port) ends.push(portHit(entry, node, port));
        }
      }
      // The panel controls that bind the pin (ui/lib/schematic-controls.js) are shown with it.
      const controls = wire ? [] : (layout?.nodes ?? []).filter((n) => n.kind === 'control' && n.binds.some((b) => b.address === hit.address)).map((n) => controlHit(entry, n));
      if (wires.length || controls.length) this.select(wire ? [...wires.slice(0, 1), ...ends] : [hit, ...controls, ...wires]);
    }
    this.flashSelection();
    return true;
  }

  /** The selection flashed for a moment (`shown-flash` on the drawing: the marks pulse, or fade with reduced motion). */
  flashSelection() {
    clearTimeout(this.flashTimer);
    this.svg.classList.remove('shown-flash');
    void this.svg.getBoundingClientRect?.();
    this.svg.classList.add('shown-flash');
    this.flashTimer = setTimeout(() => this.svg.classList.remove('shown-flash'), SHOWN_FLASH_MS);
  }

  // Level bars.

  updateLevels() {
    clearTimeout(this.retryTimer);
    this.retryTimer = null;
    if (!this.connection) return;
    const all = this.drawn && this.graph ? candidates(this.drawn, this.graph, this.metered, this.viewport) : [];
    const wanted = all.filter((c) => c.source === 'scope');
    for (const c of wanted) this.levelRanges.set(c.port, c.range);
    this.updateParameters(all.filter((c) => c.source === 'parameter'));
    const plan = levelPlan({
      wanted,
      granted: new Set(this.levelSubs.keys()),
      refused: this.refused,
      active: this.active,
      now: performance.now(),
      slots: this.connection.description?.scopes?.slots ?? SLOTS,
      scopes: this.scopes,
    });
    for (const port of plan.unsubscribe) this.dropLevel(port);
    for (const port of plan.subscribe) this.takeLevel(port);
    this.states = new Map(wanted.map((c) => [c.address, { state: plan.states.get(c.address), port: c.port }]));
    for (const c of all) {
      if (c.source !== 'parameter') continue;
      const live = this.active && this.paramStream?.subscribed;
      this.states.set(c.address, { state: live ? 'live' : this.active ? 'pending' : 'idle', port: `param ${c.port}` });
    }
    this.applyBars();
    // Only while a request could succeed; otherwise the next `scopes` says.
    if (this.active && plan.retry !== null) this.retryTimer = setTimeout(() => this.updateLevels(), plan.retry);
  }

  takeLevel(port) {
    this.refused.delete(port);
    const stop = this.connection.subscribe(
      { stream: 'scope', port, rate: LEVEL_RATE },
      (frame) => {
        const range = this.levelRanges.get(port) ?? null;
        this.levels.set(port, { ...levelSpan(frame.values, range), text: scopeText(frame.values, range) });
        this.scheduleBars();
      },
      {
        onSubscribed: () => this.markLive(port),
        onError: (error) => {
          this.dropLevel(port);
          this.refused.set(port, performance.now());
          if (error.code === 'no-scope-slot' || error.code === 'busy') this.updateLevels();
        },
      },
    );
    this.levelSubs.set(port, stop);
  }

  markLive(port) {
    for (const entry of this.states?.values() ?? []) if (entry.port === port) entry.state = 'live';
    this.applyBars();
  }

  dropLevel(port) {
    this.levelSubs.get(port)?.();
    this.levelSubs.delete(port);
    this.levels.delete(port);
  }

  /**
   * The selected instance's parameters, as one `parameters` stream (no
   * scope slot): its effective values, each scaled to its range. A new
   * set of addresses starts it again; none, or inactive, stops it.
   */
  updateParameters(wanted) {
    const addresses = this.active ? [...new Set(wanted.map((c) => c.port))].slice(0, PARAMETER_STREAM_MAX) : [];
    const key = addresses.join('\t');
    if (this.paramStream?.key === key) return;
    this.paramStream?.stop?.();
    for (const port of this.paramStream?.addresses ?? []) this.levels.delete(`param ${port}`);
    this.paramStream = null;
    if (!addresses.length || !this.connection) return;
    const ranges = new Map(wanted.map((c) => [c.port, c.range]));
    const stream = { key, addresses, subscribed: false, stop: null };
    stream.stop = this.connection.subscribe(
      { stream: 'parameters', addresses, rate: 30 },
      (frame) => {
        for (const [i, port] of addresses.entries()) {
          const v = frame?.values?.[i];
          if (!v) continue;
          this.levels.set(`param ${port}`, { ...parameterSpan(v.effective, ranges.get(port) ?? null), text: valueText(v.effective) });
        }
        this.scheduleBars();
      },
      {
        onSubscribed: () => {
          stream.subscribed = true;
          for (const entry of this.states?.values() ?? []) if (entry.port.startsWith('param ')) entry.state = 'live';
          this.applyBars();
        },
        onError: () => {
          if (this.paramStream === stream) this.paramStream = null;
        },
      },
    );
    this.paramStream = stream;
  }

  releaseLevels() {
    clearTimeout(this.retryTimer);
    clearTimeout(this.levelTimer);
    for (const port of [...this.levelSubs.keys()]) this.dropLevel(port);
    this.paramStream?.stop?.();
    this.paramStream = null;
  }

  scheduleBars() {
    if (this.barsPending || !this.active) return;
    this.barsPending = true;
    requestAnimationFrame(() => {
      this.barsPending = false;
      this.applyBars();
    });
  }

  applyBars() {
    for (const [address, shown] of this.bars) {
      const entry = this.states?.get(address);
      const state = entry?.state ?? 'idle';
      const span = state === 'live' ? this.levels.get(entry.port) ?? NO_SPAN : NO_SPAN;
      const level = `${span.lo} ${span.hi}`;
      // Written only when changed: a pan frame touches no bar. A span at one value is a 1 px tick.
      if (shown.state !== state) shown.bar.setAttribute('data-state', state);
      if (shown.level !== level) {
        const width = Math.max(span.hi > span.lo || span.hi > 0 ? 1 : 0, shown.width * (span.hi - span.lo));
        shown.fill.setAttribute('x', String(shown.x + shown.width * span.lo));
        shown.fill.setAttribute('width', String(width));
      }
      shown.state = state;
      shown.level = level;
    }
    // A selected pin's level in the sidebar: its bar's, while one shows.
    const meter = this.sideMeter;
    if (meter) {
      const entry = this.states?.get(meter.address);
      const state = entry ? entry.state ?? 'idle' : 'off';
      const span = state === 'live' ? this.levels.get(entry.port) ?? NO_SPAN : NO_SPAN;
      const text = { live: span.text ?? '…', idle: 'stopped', pending: '…', 'no-slot': 'no slot', off: 'not on screen' }[state] ?? state;
      const key = `${state} ${span.lo} ${span.hi} ${text}`;
      if (meter.shown !== key) {
        meter.fill.style.transformOrigin = 'left';
        meter.fill.style.transform = `translateX(${100 * span.lo}%) scaleX(${span.hi - span.lo})`;
        meter.state.textContent = text;
        meter.shown = key;
      }
    }
  }
}

/** A meter with nothing to show. */
const NO_SPAN = Object.freeze({ lo: 0, hi: 0, text: null });

/** The parameters one schematic stream follows at most (the host's per-callback observation limit). */
const PARAMETER_STREAM_MAX = 64;

/** A scope block as the sidebar says it: its peak in dBFS without a range, else its lowest and highest value. */
function scopeText(points, range) {
  let lo = Infinity;
  let hi = -Infinity;
  let peak = 0;
  for (const v of points ?? []) {
    if (!Number.isFinite(v)) continue;
    lo = Math.min(lo, v);
    hi = Math.max(hi, v);
    peak = Math.max(peak, Math.abs(v));
  }
  if (!range) return peak > 0 ? `${(20 * Math.log10(peak)).toFixed(1)} dB` : '−∞ dB';
  return lo > hi ? '—' : lo === hi ? valueText(lo) : `${valueText(lo)} … ${valueText(hi)}`;
}

/** A value, 4 significant digits. */
function valueText(v) {
  return Number.isFinite(v) ? String(Number(v.toPrecision(4))) : '—';
}

customElements.get('signal-schematic') ?? customElements.define('signal-schematic', SignalSchematic);
