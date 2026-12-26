# ADR 0051: The Signal Project plane: Setup, Stack, Wiring, Control, Engine

- **Status:** Accepted (2026-11-01; the owner accepted it and answered the open questions the same day). Proposed 2026-11-01. The owner's vision is quoted in the Context. Agreed with the owner: the levels, the peripherals, the Stack and the studio example. Marked *(operator)*: the operator's decisions, not objected to by the owner, and accepted with the rest. **Replaces ADR 0050** (proposed, never accepted, now withdrawn).
- **Builds on:** ADR 0009 (text is the truth), 0022 (output adapters), 0025 (`.signal` files), 0032 (windows), 0035 (a project as content, `lib.mixer`), 0037 and 0045 (slots, interfaces), **0038** (devices: roles and layouts, never hardware), **0046** (a slot's part), **0047** (plate, routing, packages, dies, deep zoom).
- **Supersedes part of ADR 0047:** §1's three layers, §5's Plate / X-ray / Board switch and the single top-level board. **Amends:** ADR 0026 §2 (one view replaces the Panel and Schematic pages), 0032 (window kinds), 0038 §10 (its Devices level becomes the Setup level), 0046 §8 and its decided question 5 (grouping several instances), and vision §3a.
- **Date:** 2026-11-01

## Context
**The owner's vision (2026-11-01, translated from Hungarian):**
> One surface: the Signal Project — an infinite virtual plane. Within it the zoom levels: Setup, Stack, Wiring, Control, Engine, Layer 1, Layer 2 … Setup is the top view, and it includes the peripherals too: sound cards, MIDI controllers, Art-Net nodes, HDMI displays, DMX universes. Inside the Setup is the primary Stack; in this project it holds the instrument cards Transport, Mono Synth, Rhythm Composer, Tape Echo, Master. The SSL 2+ could appear in the Setup view, with its four audio outputs, which are inputs for us in its virtual representation. Hardware peripherals must be connectable too. So a Stack also has a connection interface, and the primary Stack's stereo output can go to the "SSL 2 stereo audio out". The Stack view can be brought to the foreground; it then roughly fills the screen and can be scrolled. An instrument is an instrument (a "műszer"). Instruments are in a Stack, so they have equal width. A Signal Project can have several Stacks. The Signal Project's plane is the whole setup, which can contain the virtual representation of the physical peripherals.
>
> The Instrument has a front panel with UI elements on it (Knob, Fader, Button …). The wiring of every such UI element is the Control plane, the sheet under the panel. As in the physical world, the controls sit on a PCB and are wired there. The Control view is this. For example, to connect a MIDI controller to the Mono Synth's cutoff knob, you connect the MIDI controller's MIDI cable to the cutoff (and, as in reality, address it). So the Control view is essentially the cabling of control.
>
> I thought there could be a mixer, because there is none in this stack now. Deck, Stack, Rack are roughly the same. Not "Rack", because physical racks exist and this needs a unique term. "Deck" was a variant, but "Stack" fits better. A Stack is a collection of equal-width instruments. It is primarily a visual grouping, and also a logical one, since it has a boundary. It should be possible to import and export Stacks, and Instruments too.

**Why ADR 0050 is withdrawn.** It started at the panel (one project, one plate, derived cards). The vision puts the machine and several Stacks above the panel and makes instruments exportable units. Its Control level and per-level renderings carry over; its morph, `owns` and logos do not.

**What exists (fact, main dca6e2a):** a Panel page (ADR 0047's plate) and a Schematic page (plate over one board, a layer switch). The studio's plate is five full-width cards stacked vertically, already a rack (title, MONO SYNTH, RHYTHM COMPOSER with the tempo knob, TAPE ECHO, master). ADR 0046 phase 1 is built. ADR 0038 is accepted, not built (M4.1): one `std.audio_out`, and the Setup's `[output]` and `output_channels` (its short form of `[play.main]`). On 0.3 the owner said: no release now; "not bad but not good enough, a bit of a dead end; we step back to step forward".

## Decision

### 1. One plane, levels by zoom
A project is drawn as one infinite **plane**, `<signal-plane>`. The zoom and the focused Stack decide the level:

| Level | Shows | Cables |
|---|---|---|
| **Setup** | every Stack as its column of front panels, in miniature; this machine's peripherals; role endpoints | Stack ↔ peripheral, Stack ↔ Stack |
| **Stack** | one Stack, its width filling the stage, scrolled vertically: live front panels | none: a driven control shows its moving arc |
| **Wiring** | the same Stack from behind: each instrument a box in its own rectangle, with its interface pins and the Stack's edge pins | between this Stack's instruments and to its edge |
| **Control** | one instrument's control plane: its controls where the panel has them, its engine as one package | binding legs, automation, external control cables |
| **Engine** | the package's die: the instrument's DSP graph | inner wiring |
| **Layer 1, 2 …** | composites and slots inside, recursively (ADR 0047 §8) | inner wiring |

Each level is a separate rendering (own SVG group, layout and cache), as in ADR 0050. Below Engine is unnamed depth; breadcrumbs name the instances.

### 2. Peripherals
- **One box per device of this machine** (one box even if it plays and records). Phase 1: audio devices from the inventory (ADR 0038 §10).
- **Port labels use the device's own names, and the drawing follows our signal direction** (agreed). The SSL 2+'s "Out 1–2" and "Out 3–4" are **inputs** on its box (on its left edge), because we send to them. Its "In 1" and "In 2" are outputs. The names come from CoreAudio where it reports them.
- **Role endpoints** are the project's device slots (ADR 0038 §3; `std.audio_out` is `main`, stereo). Each is drawn on the channels that its role is bound to ("main · stereo" on SSL 2+ Out 1–2).
- **Later kinds** (ADR 0038 §11), same rule: a MIDI controller's outs as event outputs, an Art-Net node or DMX universe as vector inputs (M6), an HDMI display as a visual input (visual output).

### 3. Portability: what the project stores, what the machine stores *(operator)*
ADR 0038's portability is kept: **a project names roles and layouts ("main stereo out"), never hardware.** The Setup level is where the project meets this machine, showing the devices its Setup binds the roles to; on another machine, that machine's devices stand in the same place.

| Where | What | Travels |
|---|---|---|
| `project.toml` | role endpoints (device slots), and the connections into them | yes |
| `ui/plane.toml` (§4) | the Stacks, their instruments in order, their places | yes |
| the Setup | role → device and channels, for every project (`[play.<role>]`, `[capture.<role>]`; today `[output]`, `output_channels`) | never |
| `devices.local.toml` | this project's routing overrides on this machine (ADR 0038 §6), and where its peripherals stand on the plane (`[plane."<device id>"] at`) | never |

- **A Setup-level cable is two texts drawn as one:** the project's connection `master.l → out.l` and the binding `[play.main] channels = [1, 2]`. Dragging its device end to Out 3–4 rewrites only the binding, for "this project" or "all projects" (ADR 0038 §10).
- **Peripheral places** are derived, deterministically: devices that receive from Stacks stand to their right, devices that only send stand to their left, in inventory order. Dragging a peripheral writes its place into `devices.local.toml`.
- **No device, or an unknown one:**
  - **bound but absent:** a hollow box with the Setup's name, "not present", dashed cables; what is heard follows ADR 0038 §4, §10;
  - **a role not bound here** (`click`): a hollow endpoint beside the Stack, "not heard on this machine", with "Play on …";
  - **no audio device, or headless:** role endpoints only (renders never read the Setup);
  - **unusable** ("other clock", ADR 0038 §8): greyed with the reason. Kinds not built yet are not drawn.

### 4. The Stack
- **A Stack is a vertical column of instruments of equal width,** like a 19-inch rack. A project has one or more Stacks. The first is the **primary** Stack.
- **It is a grouping in project text, not a graph level** *(operator)*: its instruments are top-level instances, so no address contains the Stack's name, and moving an instrument between Stacks changes no plan and no golden.
- **`ui/plane.toml`:**

      schema_version = 1
      [[stack]]
      name = "primary"             # [a-z][a-z0-9_]*, unique
      at = [0, 0]                  # top-left on the plane, in pu; absent: laid out
      width = 160                  # pu (ADR 0047); every front panel is this wide
      instruments = ["card:transport", "card:mono-synth", "card:rhythm-composer", "card:tape-echo", "card:master"]

  - An entry names a top-level slot with a part (`"mono_synth"`, the full form, §5) or a card of `ui/main.html` (`"card:<id>"`, the migration form).
  - `plane.check`: an unknown name or an instrument listed twice is an error; a top-level instance in no instrument is a warning, drawn in an "unstacked" tray at the Setup level.
- **Without the file,** one primary Stack is derived from the panel's cards in plate order, at the plate's width.
- **Equal width:** each front panel is laid out at the Stack's width; a narrower one is centred between blank side plates, a wider one scaled down whole with a warning. Heights vary, like rack units. A fixed 2 pu rail separates instruments at every level, so nothing moves between Stack and Wiring.
- **The boundary:** a Stack's interface is **derived, never written**. It has one edge pin per instrument port that a connection joins to something outside the Stack (another Stack, a role endpoint, an unstacked instance). Inputs are on the left, outputs on the right, and the pins are grouped per instrument (`master l r`).

### 5. The Instrument *(operator)*
An instrument is **a top-level slot with a part**. ADR 0037's and 0046's model fits import and export, and it has a boundary of its own:

| The owner's word | Existing concept |
|---|---|
| Instrument | a top-level slot (ADR 0037) |
| its connection interface | the slot's interface (ADR 0037, 0045) |
| Front panel | the slot's part, a small plate (ADR 0046, 0047 §4) |
| Engine | the slot's content (`load`, or its own inside) |
| Export / import | "Save slot as project…" (ADR 0046 §9); `vendor --slot` or `load` (ADR 0035 §11) |

**Built and to be built** (amended 2026-11-01 after the review: the table and the list below cite concepts as if they all existed; they do not):

| Concept cited | State | Milestone |
|---|---|---|
| A top-level slot, its content (`load`, its own inside) | built (ADR 0037 phases 1–3) | M3.2 |
| The slot's interface | built (ADR 0037; ADR 0045 phase 1, the format and checks; its editing is phases 2–4) | M3.2; editing M3.4 |
| The slot's part, a small plate | built (ADR 0046 phase 1; ADR 0047 §4) | M3.2 |
| The migration form (a card as an instrument, ADR 0050 §2's assignment, blank panels) | built (`ui/lib/plane-instruments.js`) | M0.4 phase 1 |
| `slot.group` of **one** instance (Group into slot) | built (ADR 0046 phase 1) | M3.2 |
| `slot.group` of **several** instances (Make instrument) | to be built; needs a written, round-trippable form of the grouping and of the inherited seed first | M0.4 phase 3 |
| A scope root inheriting the run's seed (ADR 0035 §4, extended) | to be built: `ScopeDef.seed` (`crates/signal-graph/src/def.rs`) is a mandatory `u64` today, and an inherited seed has no text form yet | M0.4 phase 3 |
| "Save slot as project…" (ADR 0046 §9) | to be built (ADR 0046 phase 3) | M3.4 |
| `vendor --slot` (ADR 0037 phase 4) | to be built; `signal vendor` copies library composites only | M3.3 |
| The role endpoint's card for `out.gain` and the output meters (ADR 0038 §10) | to be built; the plane draws the endpoint as a pill on its device's channels | M0.4 phase 3 |

So phase 3's order is: the inherited seed's text form and several-instance grouping (Make instrument), then export through M3.4's "Save slot as project…" and import through M3.3's `vendor --slot`; `load` (Link) is there now.

- **The migration form:** a panel card listed in a Stack is drawn as an instrument. The card is its front panel. Its engine is the instances its controls bind, assigned by ADR 0050 §2's rules (a leftover becomes an instrument with a generated panel). Its interface is derived from the connections crossing it. A card with no instances (the studio's title) is a **blank panel**. It cannot be exported until it is made an instrument.
- **Make instrument** turns a card into a slot instrument. It is ADR 0046's `slot.group` **extended to several instances**, which answers ADR 0046's question 5:
  - the instances move into the slot's own inside (`/kick` becomes `/rhythm/kick`), and the card becomes the part;
  - **seeds kept:** the inside is a scope root inheriting the run's seed (ADR 0035 §4, extended, domain-free), so `/rhythm/kick/noise` draws `/kick/noise`'s stream;
  - **not byte-identical:** addresses and the log change, and a plain fan-in across instruments may reorder; the audio is compared;
  - controls binding outside the instrument stay out of the part: the studio's `out.gain` and output meters move to the role endpoint's card (ADR 0038 §10).

### 6. Front panel and Control plane
- **The front panel** is today's panel card or a slot's part, laid out as ADR 0047 §2 lays out the plate. Edit layout works on it at the Stack level.
- **The Control plane** is ADR 0050's L2 Control, inside the instrument's rectangle: the controls at their panel positions; the engine as one package near them (ADR 0047 §5); binding legs as ribbons into its connector (§8b); **automation** (connections into bound parameters, into the control's input); and **external control cables** landing on a control from outside. Landing one on a parameter outside the interface adds it to the interface in the same patch.
- **ADR 0050 §11 is carried:** the pointer is the setting, a moving arc the effective value (on the front panel too), and a readout the inner value.
- **Addressing** (a MIDI CC on the cable, the owner's "address it") comes with MIDI in M6, as a badge where the cable lands.

### 7. Cables that cross levels
A cable is drawn **as a port on each boundary it crosses**, as ADR 0047's bond wires join a package to its die. A MIDI cable from a peripheral to the Mono Synth's cutoff is drawn like this:
- **Setup:** from the peripheral to a pin on the primary Stack's edge;
- **Wiring:** from that pin to a pin on MONO SYNTH's edge;
- **Control:** from that pin to the cutoff knob;
- **Stack:** only the knob's moving arc.

The pins derive from the one connection in `project.toml`; nothing is stored. Tracing (ADR 0030) highlights every level's part.

### 8. Zoom, focus and fades
- **Setup → Stack is focus.** A click on a Stack's header, Enter, or zooming until it fills the stage fits its width (ADR 0047 §2); the wheel then scrolls it vertically, and Setup cables and other Stacks fade to `SURROUND`.
- **Stack → Wiring is a cross-fade in place.** It happens in a zoom band past the Stack's fit (1.5× to 2×, tunable).
  - Each instrument keeps its rectangle, so no morph is needed.
  - Cables run in channels on both sides of the Stack and cross it in the rails (ADR 0047 §6's tracks).
- **Wiring → Control → Engine → Layers are nested footprints** under ADR 0047's semantic zoom. The instrument under the zoom point opens, and the others fade to `SURROUND`.
- One curve in and out, no timer. Zoom never changes the selection. Escape goes out a level, Enter goes in. The Plate / X-ray / Board switch is removed.

### 9. Editing, and what is text
| Level | Edits | Written by |
|---|---|---|
| Setup | Stack places, new Stacks, cables between Stacks or to role endpoints, peripheral places | `plane.write`; `patch`; the role binding (§3) |
| Stack | operating controls, Edit layout, instrument order and moves, Make instrument, import | `commit`; `panel.write`; `plane.write`; `patch` |
| Wiring, Control | patch cables, binds, automation, external control cables | `patch`; `panel.write` |
| Engine and below | inner wiring, positions | `patch` at the level; `schematic.move` |

- **Protocol additions:** `plane.read` and `plane.write` (checked as `panel.write` is), the MCP tool `write_plane`, and ADR 0038's `devices` message. *Amended 2026-11-01: none of the four is built.* Phases 1 and 2 need no plane writer: the plane reads `ui/plane.toml` as a served file (`/project/plane.toml`), its edits are `patch`, `panel.write`, `device.route` and `device.unroute`, and only `slot.group` (and its undo, `panel.restore`) writes `ui/plane.toml`. Stack places, new Stacks and instrument order (the Setup and Stack rows' `plane.write`) wait for phase 3, with the writer; the Setup's changes reach every window by the `setup` push (`ui-protocol.md`), not by a `devices` message.
- **View state** (focused Stack, zoom, scroll) is per window in `ui/windows.toml`; all else derives from §3's files. *Amended 2026-11-01:* **built:** the focused Stack, the opened instrument and the zoom are not kept (a window opens on the Setup level, the whole plane fitted); the one piece of view state kept is the expansion of "Other devices", per viewer in the browser's `localStorage` (`signal.plane.otherDevices`, as the schematic's sidebar collapse), never in the project's files. **Planned:** focused Stack, zoom and scroll per window in `ui/windows.toml` (ADR 0032), with phase 3 (M0.4); `localStorage` stays for the per-viewer conveniences.

### 10. Import and export
**No new format: an exported Instrument or Stack is a project** (ADR 0025, 0035).
- **Export an Instrument:** ADR 0046 §9's "Save slot as project…". The content becomes its composites, the interface becomes `[exports]`, and the part becomes its `ui/main.html`.
- **Import an Instrument** into a Stack: a slot whose own inside is a copy of the project (`vendor --slot`) and whose part is its panel; "Link" writes `load = "<path>"`, read-only.
- **Export a Stack:** a project with its instruments as they are, the connections among them, its edge pins as `[exports]` and a one-Stack `ui/plane.toml`; role endpoints are left out.
- **Import a Stack:** its instruments are copied in, and a name that collides gets a suffix (`mono_synth_2`) with its connections rewritten. The edge pins stay unconnected, to be cabled at the Setup level.
- Each import is one patch and one undo.

### 11. Pages and windows
The Panel and Schematic tabs become one plane tab (Parameters and Setup stay); a schematic window (ADR 0032) becomes a plane window, as do `/schematic` and `/project/main.html`. A panel window shows chosen front panels and **never zooms past Stack**, so a performance surface cannot fall into Wiring.

### 12. Migration
| Today | Under this ADR |
|---|---|
| ADR 0047's plate (`plate`, `place`, Freeze, scaling) | **Kept as front panels.** The plate's cards become the primary Stack's instruments. The Stack sets each card's vertical position; `place` keeps its height and its x |
| ADR 0047's layer switch and its one board under the plate | **Retired** (`LAYERS` and the fades in `board-view.js`, the bar's buttons); the board splits into Wiring and Control |
| ADR 0047 §6–8b (routing, ribbons, lanes, connectors, packages, dies) | **Kept** at Wiring, Control, Engine and below |
| ADR 0046's parts, open slot card, faces, Group into slot | Parts are front panels; the open slot card is the instrument in its Stack; Group into slot becomes Make instrument |
| ADR 0038 §10's Devices level | the Setup level's peripherals |
| ADR 0050 | withdrawn; §1, §6 and §8 above say what is carried |
| the studio | Phase 1, `ui/` only: a TRANSPORT card takes the tempo knob (the owner's list); `ui/plane.toml` lists the cards. Phase 3: Make instrument per card moves the golden's log and manifest, **the owner's decision** |

Other projects keep a derived primary Stack; none stops opening.

### 13. The mixer: a planned content change
The owner suggested a **Mixer** instrument for the studio Stack, which has only `bus` (`std.mix`). It builds on **`lib.mixer`** (ADR 0035 §9, its phase 3, not built: four stereo channels with level, mute, balance, and a master level). **It changes `projects/studio`'s golden render** unless exactly transparent, which dB levels through `std.gain` make unlikely for the studio's 0.45 and 0.55 gains. **The owner decides when it is built.**

### 14. The hard rules
- **Rule 1:** Stacks, instruments, the plane and peripherals are project and UI concepts (`ui/`, `signal-ui`, and `signal-project` for Make instrument and import/export), never engine ones. The one graph addition is a scope root's inherited seed, which is domain-free. `domain_scope.rs` is unchanged.
- **Rules 2 and 3:** the plane changes no plan, render or log; rebinding a role uses ADR 0038 §5.7's path (a fixed matrix prepared on the control thread); every layout is deterministic in ADR 0047 §6's sense.
- **Rule 4:** §3, §9. **Rule 6:** measures are shown, never choose; every phase ends with the owner's verdict. **Rule 7:** no dependency.

### 15. Terminology
Vision §3a gains Setup level, Stack, Instrument (replacing the proposed role tag), Front panel, Control plane and Peripheral, marked accepted (2026-11-01). Plate and Board become drawings: the front panels, and the Wiring and Control drawings.

## Alternatives considered
- **ADR 0050:** no place for the machine, several Stacks or exportable units.
- **Device names in the project:** the literal reading, but it fails on other machines and leaks the author's studio (ADR 0038).
- **A Stack as an include or composite:** an include is read-only in its host; a composite moves every address and golden.
- **Instruments as presentation only** (ADR 0050's cards): not exportable; kept as the migration form.
- **Peripheral places in the Setup:** projects arrange planes differently.

## Consequences
- **`ui/`:** `<signal-plane>` joins `panel.js` and `schematic.js`, with pure, `node:test`-tested modules for the plane, Stacks, peripherals, derived interfaces and zoom. The Control plane is ADR 0047's board restricted to one instrument. The layer switch and the whole-level board go.
- **`signal-ui`:** `ui/plane.toml`, `devices`, `write_plane`. **`signal-project`:** Make instrument, import and export, peripheral places. **`signal-graph`:** the inherited seed. **`signal-app`:** one plane tab, plane windows.
- **Docs:** `ui-controls.md`, `project-format.md`, `ui-protocol.md`, `agent-interface.md`.
- **M4.1 only in part:** phase 1 needs the inventory and today's `[output]` (role `main`). Other roles and capture wait for ADR 0038's phases 1–2.
- **Lost:** one drawing of every top-level wire; tracing crosses levels instead.

## Tests
1. `ui/plane.toml`: parse, check, write; the derived default of every example project snapshotted; key order irrelevant.
2. Portability: §3's cases with a scripted SSL 2+, a laptop output, no device and an absent device; no project file written; plans and renders byte-identical.
3. Peripherals and Stacks: device names, our direction, equal widths, edge pins exactly where connections cross, deterministic layouts.
4. Zoom: band opacities monotonic, exactly 0 and 1 at its ends; no rectangle moves; selection unchanged; no layout per zoom frame.
5. Boundaries: one pin per boundary a connection crosses, meeting.
6. Edits send the expected messages; undo restores files byte for byte.
7. Make instrument: streams equal (oracle); audio compared and reported.
8. Import and export: an export imported back plans as the original, under its new address.
9. Performance, measured on the Mac: at most 5 000 drawn elements, 50 fps on the studio and `library-demo`.
10. Every project passes `signal ui check`; no golden changes through phase 2.

## Phases (toward 0.4)
| Phase | Delivers | Exit |
|---|---|---|
| 1. The plane | `<signal-plane>`; `ui/plane.toml`; Setup and Stack levels; focus and scroll; audio peripherals from the Setup; role endpoints and Setup cables; front panels in the Stack; zoom fades | Tests 1–4, 9, 10. **The owner opens the studio,** sees the SSL 2+ with the primary Stack cabled to Out 1–2, focuses and scrolls the Stack, and gives his verdict on the fades |
| 2. Wiring and Control | the Wiring level and its derived interfaces; the Control plane with ADR 0050 §11; external control cables (addressing comes later, with MIDI); editing | Tests 5, 6. **The owner's verdict** on the studio's Wiring and on an LFO and an external cable driving the cutoff |
| 3. Engine, import and export | Engine and Layers; Make instrument; import and export of Instrument and Stack; the old tabs retired | Tests 7, 8. **The owner** moves the Mono Synth and a Stack between projects and **decides** on the studio's golden |
| 4. The mixer | `lib.mixer` and a Mixer instrument in the studio | **The owner's listening verdict and golden decision** |

A new `MAJOR.MINOR` (0.4) is the owner's decision, proposed when phases 1–3 pass.

## Answered questions (2026-11-01)
1. **The tab's name** (owner): **Signal Project**.
2. **Stack width** (operator): 160 pu; no half-width instruments for now.
3. **Front panels at the Setup level** (operator): live.
4. **Wiring** (operator): the back of the rack only; a flow arrangement may come later.
5. **Logos** (operator): an identifier only, not a way into the engine.
6. **The mixer** (owner): it replaces `bus`, with four channels: synth, drums, echo return and a spare. The golden decision is still taken when it is built (phase 4).
7. **Make instrument on the studio:** still open; decided at phase 3.

## Amendment (2026-11-01): machine-local state, and test 9 measured *(operator)*
Operator decisions on the owner's delegation, after the review of 2026-11-01 (`adr-0051-prerequisites-and-local-state`, local-state half; `plane-performance-budget`). The rest of this ADR stands.
- **Machine-local state of a `.signal` project** (§3's `devices.local.toml` row): a `.signal` project's working folder is removed on close and the file is never packed, so its routing and peripheral places would be lost. They live outside the project, in `Local/<id>/devices.local.toml` beside the Setup, keyed by a project id that Signal.app's saves write in the archive's comment (never an entry, so no plan, render or golden changes); reopen, move and Save As keep or copy them, copies share one state until Save As. Folder projects keep the file in their folder. The decision and its rules are ADR 0038 §6's amendment of 2026-11-01. §3's table reads: `devices.local.toml` (a folder project's, in its folder; a `.signal` project's, beside the Setup), travels never.
- **Test 9, measured** (`docs/benchmarks.md` "The Signal Project plane"; headless Chrome on the M-series Mac, not WKWebView): the studio, `library-demo` and a three-Stack studio run at 58.5–60 fps through Setup, Stack, Wiring, Control and Engine, with at most 2 524 drawn elements. Two costs were found and changed: every front-panel control's 30 Hz `parameters` stream repeated its last frame about 93 % of the time (now sent on change, with a 1 s keep-alive), and controls off the stage (cards scrolled away, the hidden Engine board's plate) kept streaming (they now pause off the stage). `<signal-plane>` gained a dev-only `metrics()` counter. The owner's verdict in Signal.app is still the exit condition: phases 1 and 2 stay "built, owner verdict pending".

## Amendment (2026-11-02): the owner's interactive session *(owner)*
The owner's decisions while trying the plane in Signal.app (`./start.sh --dev`). They change §8's navigation and §11's names; the levels themselves stand.
- **Names.** The window's tabs are **Deck** (the plane), Parameters and **Config** (the Setup tab); the File menu's Interface Setup… is **Interfaces Config…**. The plane's top level is called **Project** in the bar (the "Setup level" of this ADR).
- **The bar is the navigation.** The level bar sits at the toolbar's right end (docked, `dockBar`), visible on the Deck tab. Every layer has a button, always shown: Project · Stack · Wiring · Control · Engine; then the zoom (− ratio +); then **one Edit switch** that edits the shown layer's arrangement (built at the Stack: Edit layout of `ui/main.html`, in place; the other layers' Edit is still to be built). No second toolbar and no Done.
- **Layer and zoom are independent** (trial, the default): a layer button alone chooses what is drawn, each drawing wholly in or out; the zoom only scales, opening and focusing nothing. Control and the Engine open the instrument in the middle of the stage (else the one opened); the Engine lays that instrument's board to fill the board's stage. Enter and Escape step through the layers. §8's coupled zoom (the levels as fades of one zoom) is kept behind localStorage `signal.plane.coupled` = "1".
- **The pointer, the same on every layer.** A mouse's wheel zooms about the pointer, over a knob or a fader too; Shift with it pans up and down; a trackpad's two fingers pan and a pinch zooms; the right or the middle button held pans at once, and a right click that does not move opens the context menu on its release. The left button is always the element's own action, never a pan. The Engine's board and the Edit layout editor keep their own.
- **Knobs and faders.** A click without a move grabs the control: it follows the pointer with no button held until the next click or Escape (`stickyDrag`); the double-click and the held drag are as before.
- **Setup level.** Every device has a box of its own (the "Other devices" list is gone), the ones in use first. The main window opens maximized.

## Amendment (2026-11-03): the Engine is a layer of the plane *(owner)*
The owner's decisions after trying the 2026-11-02 Engine. They replace §8's Engine (ADR 0047's board laid on the cube) and the 2026-11-02 amendment's board placement; the rest stands.
- **One view for every layer.** Stack · Wiring · Control · Engine keep the zoom and the position; a layer changes only what is drawn. The bar has no Project button: the whole project is the Stack layer's.
- **Control shows every instrument** of the focused Stack at once; a press on one opens it.
- **The Engine is drawn on the plane** (`ui/lib/plane-engine.js`), not by the embedded `<signal-schematic plane>` board (removed from the Deck; the standalone schematic page stays). Every instrument's instances are cards in the Deck's look inside the instrument's own rectangle, with their signal connections; parameter legs and controls are the Control layer's and are not drawn there.
- **Composites open by zoom, in place and recursively**: a chip's inside fades in within its card's body as the card grows on screen; the bar shows Layer 1, Layer 2 … while the view is inside one; a chip's context menu has Show Chip.
- **Editing at the Engine** (`ui/lib/plane-engine-edit.js`): the bar's Edit switch; connect by dragging pin to pin, Delete, Add module…, Remove, through `patch` with the plane's one undo history. Inside a chip the edits are the composite definition's (every instance), as in the schematic.
- **Lines** on the Deck are solid (no dashes) and turn at 45°, as a circuit board's traces (localStorage `signal.plane.corners` = "round" restores arcs).
- **One engine package at every layer** (the owner's request later on 2026-11-03): each instrument's audio engine is one package (the cube, `ui/lib/plane-package.js` `packageOf`), at the same place with the same signal pins at Wiring, Control and Engine: placed in the front panel's free room nearest its controls, never over a control (as large as the room allows, smaller where it is small). Wiring's cables end on its pins (inputs left, outputs right; a cable runs level from its pin across its instrument's faint box into the channels); Control draws it with its connector and automation pins as before; the Engine shows it closed at its place, and zooming in reveals its inside in its body, entering and leaving at its pins: the package is the top-level chip, so the bar shows Engine (packages closed), Layer 1 inside a package, Layer 2 inside a composite in it, and so on.

## Note (2026-11-14): phase 3, the inherited seed's text form *(operator)*
The first of phase 3's prerequisites (§5's table), decided and built by the operator on the owner's delegation ("mehetünk"):
- **Text form:** `seed = "run"` on a slot that loads a module (its own inside included). The slot instance is a scope root (ADR 0035 §4) whose seed is the run's: `signal_graph::ScopeDef::seed` and `signal_core::StreamKey::seed` became `Option<u64>`, `None` meaning the run's seed (`RngStream::for_key` takes the master seed then). An instance inside draws the stream it drew at its address relative to the slot, so `/rhythm/kick/noise` draws `/kick/noise`'s, under the project's seed and under `--seed` alike. A plan's JSON writes `"seed": null` for it; a fixed seed is written as before, so no golden or plan snapshot changes.
- **Where it is refused:** a module instance, an empty slot, a slot loading a project (an include keeps its own seed scope, ADR 0035), an included project. A live edit that adds, removes or changes it changes survivors' streams and is refused (restart), as an include's `seed` is.
- **Tests:** `crates/signal-graph/tests/scopes.rs` (`a_root_may_inherit_the_run_s_seed`), `crates/signal-project/tests/content.rs` (`a_slot_inheriting_the_run_s_seed_keeps_its_streams`: a noise moved into a `seed = "run"` slot outputs what it output at the top, bit for bit, under two run seeds).
- **Next:** several-instance grouping (Make instrument), which writes `seed = "run"` on the slot it makes.

## Note (2026-11-14): phase 3, Make instrument *(operator)*
The second prerequisite (§5's table: `slot.group` of several instances), decided and built by the operator on the owner's delegation:
- **`slot.make`** (`docs/ui-protocol.md`): at the top level, module instances move into a new slot's own inside with their entries as written and the connections among them. Every connection across the boundary goes through an auto port of the slot and an export of the same name, `<instance>_<port>`; so does every port and parameter of a moved instance that a panel binds, because a parameter inside a composite is no control (`signal ui check` refuses a knob on `/rhythm/kick.tune`), which is also how ADR 0046's Group gives its interface the bound names. The slot is written with `seed = "run"`, in the first moved instance's place.
- **The audio is unchanged, bit for bit**, not only compared (§5 expected "not byte-identical … the audio is compared"): with one connection per input (ADR 0054) nothing sums in address order, and `seed = "run"` keeps every stream. Test 7: the studio's drum machine (its step sequencer with its pattern, the seven 909 voices, their two mixers) made into `rhythm` renders the studio's audio hash, and `signal ui check` passes (`crates/signal-cli/tests/mcp.rs`, `make_instrument_on_the_studio_keeps_its_audio`). Addresses and the log change.
- **The panels** (the host's): the controls whose `bind` lies on the moved instances move into the slot's part, every binding attribute (`bind` and `*-bind`, such as the step grid's `step-bind`) rewritten to the slot's port; a control that stays is rebound to the slot's absolute port. ADR 0046's `bound_on` now counts `*-bind` attributes too, so Group into slot puts a step grid's `step` into the interface as well.
- **Undo** is byte-exact for every file: `level.restore` (the level's whole text, while it is the made one), `composite.file` and the panels' `panel.restore`s.
- **On the plane:** a card instrument's context menu (Stack and Wiring layers) has **Make Instrument**: its engine (the instances the card's controls own, no slot or device slot) into a slot named after the card's title (`ui/lib/plane-instruments.js`, `makeInstrumentOp`).
- **Refused for now:** slots, includes, device slots and `gpu` instances among those moved; an export of the level naming one; a composite level. The role endpoint's card for `out.gain` (§5's last row) is not built: a control on a device slot simply stays on the host panel.
- **Next in phase 3:** export (M3.4's "Save slot as project…") and import (M3.3's `vendor --slot`).

## Note (2026-11-14): phase 3, an instrument's export and import *(operator)*
M3.4's "Save slot as project…" and M3.3's `vendor --slot`, as far as an Instrument needs them (ADR 0046 §9, ADR 0037 phase 4; the owner: "haladjunk ahogy lehet"):
- **Export** (`signal slot-export <project> <slot> --out <dir>`, `signal_project::export::export_slot`): the slot's content becomes the project: an own inside's (or a project composite's) instances, connections and exports as `project.toml`'s, a primitive or library content as one instance named after the slot with every interface port exported; the project composites it uses (transitively) and the patterns it names are copied; values set on the slot reach the instances its exports reach; the host's sample rate and seed (under `seed = "run"` the project alone draws the streams the slot drew); the part becomes `ui/main.html` with each `.p` rooted on its export (`.kick_tune` → `/kick.tune`). No audio sink is added: the project is a content, as an include is. Refused: a slot holding a project (that folder is the project already), an empty slot, a `map`, `voices`, a content with slots inside.
- **Import**, in two steps as §10 has it: **Link** is `load = "<path>"` (built); **copy** is `signal vendor <project> --slot <slot>` (`vendor::prepare_slot`): the linked project becomes the slot's own inside, its composites and patterns copied (a name the host has with another text copied as `<slot>_<name>`, the references rewritten), its panel the slot's part (each binding on a port an export reaches rebound to `.name`; a part the slot has is kept), and the slot gets the project's seed scope as its `seed`. So a number is now a valid `seed` on a slot that loads a module (a scope root with that seed); on an empty slot any `seed` is an error.
- **Test 8** (`crates/signal-cli/tests/mcp.rs`, `an_instrument_saved_linked_and_copied_back_keeps_the_studio_s_audio`): the studio's drum machine made an instrument, saved as a project, linked back, then copied in: the studio's audio hash at every step, and `signal ui check` passes.
- **On the Deck** (same day): Save Instrument as Project… and Make Own Copy on a slot instrument, Import Instrument… on the empty background; Signal.app answers the page's `folder.choose` with the system's chooser (a save panel for the new folder, an open panel for a project), a browser asks for a path. The host's `slot.export`, `slot.import` (the linking `slot.add`, sent as a patch, so one undo) and `vendor` with `slot` do the work (`crates/signal-ui/tests/file_write.rs`, `an_instrument_is_saved_imported_and_copied`). Not tried in Signal.app by the operator (the chooser is modal and native): the owner's trial.
- **A Stack's export and import** (same day; `crates/signal-ui/src/stacks.rs`): Save Stack as Project… writes the Stack's slots as they are (its card instruments made instruments first), their own insides with what they use, their parts, the connections among them, its edge pins as `[exports]` (`<slot>_<port>`), a `ui/main.html` of slot cards and a one-Stack `ui/plane.toml`; role endpoints stay behind. Import Stack… copies a project's slots in as a new Stack, a name the host has suffixed (`voice` → `voice_2`, its own inside `voice_2_inside` with it), clashing composites and patterns copied as `<stack>_<name>`, the connections among them rewritten, the edge pins left to be cabled, the Stack placed right of the others. It writes several files (`signal vendor`'s all-or-nothing writer), so it is undone by hand, not by the plane's undo: the one-undo rule of §10 holds for an Instrument's import (a patch), not yet for a Stack's. Test: `crates/signal-ui/tests/file_write.rs`, `a_stack_is_saved_and_imported`.
- **Still to come in phase 3:** the old tabs' retirement, and the owner's trial (moving the Mono Synth and a Stack between projects in Signal.app).

## Note (2026-11-14): phase 3 code-complete; phase 4's `lib.mixer` *(operator)*
- **Phase 3:** the old Panel and Schematic tabs were already gone (Deck, Parameters and Config, the 2026-11-02 amendment), and the Engine and its layers are built (2026-11-03): with Make instrument and the Instrument and Stack import and export above, phase 3's code is complete. Its exit is the owner's trial: moving the Mono Synth and a Stack between projects in Signal.app, and the studio's golden (Make instrument keeps the studio's audio bit for bit, so a made studio needs no new golden audio; its manifest's file hashes change only if the studio's files are changed).
- **`lib.mixer`** (ADR 0035 §9; `crates/signal-lib/lib/mixer.toml`): four stereo channels with level (dB, exactly silent at −120), mute (a 5 ms `std.lag`, which reaches its target exactly) and balance, summed in channel order, a master level. Pinned (`b608f416505c7717`, in the changelog's 0.4 section); `a_silent_mixer_channel_is_bit_neutral` proves a channel at −120 dB or muted equal, as numbers, to the channel unconnected. Not in the library demo (its golden is never regenerated).
- **The studio's Mixer is the owner's decision** (§13): a trial copy with `lib.mixer` in place of `bus` (each channel at the old gain in dB, 0.45 → −6.936 dB, the mixer's left side into the mono dc and limiter) renders within −147 dB of the studio (largest difference 1.5e-8, f32 rounding), so it is not bit-identical and would change `projects/studio`'s golden.

## Note (2026-11-14): the studio's Mixer *(operator)*
The owner's golden decision (§13, phase 4): "igen". `projects/studio`'s `bus` is `lib.mixer`, its channels at the old gains in dB (drums a and b at −6.936 dB, the echoed synth on c at −5.193 dB, d the spare), each mono source on both sides of its channel, and a `std.dc_block` and `std.tanh_shaper` per side (`dc_r`, `limiter_r` into `out.r`); at balance 0 the sides are equal. The panel's MIXER card (level, balance and mute per channel, the master level) stands before the master card in `ui/plane.toml`. The echo stays an insert on the synth's channel, so answer 6's "echo return" channel is not built (drums take two channels, as the two drum sub-mixes did): a send would change what the echo's volume knob means. The master card holds both sides' chains (a scope per side, so `dc_r` and `limiter_r` are its instruments, not the mixer's), and the primary Stack has an edge pin per side. A trace from the synth now ends at the mixer's pins, as at every library composite. The board's tests (ADR 0047) read the studio's M2.11 structure, frozen as `ui/lib/fixtures/board/studio.json` beside its frozen panel, so their snapshots and measures did not move. The goldens of the studio, two-studios and two-decks were written again (largest difference 1.49e-8, the log unchanged; `experiments/m0-4-studio-mixer/verdict.md`). Phase 4's exit, the owner's listening, is met the same day: "Meghallgattam, szól, működik, tökjó."

**2026-11-14, the outside audit's findings on phase 3** (operator). An independent audit of 31 October–14 November found, among eight issues, three in the instruments' moves; fixed with its probes kept as tests (`signal-project/tests/audit_20261114.rs`, `audit_seed.rs`, `signal-ui/tests/audit_20261114.rs`, `audit_includes.rs`): Save as project kept a slot's value through an export written as a table (`{ to = "g.db", min, max }`), and writes the slot's own integer seed into the saved project, not the host's; a Stack export takes a project composite a slot loads even when it is shared (no `inside_of`) with what it uses. **Decided here:** importing a Stack whose instrument has `seed = "run"` from a project whose seed differs from the host's writes that seed as an integer, so the instrument keeps the random streams it drew where it was made (the audit asked for the intended behaviour to be stated: moving an instrument keeps its sound, as a saved instrument does).


## Note (2026-12-02): a cable pulled by its plug at Wiring *(operator)*
The owner, during the phase 2 trial: "Nem tudok most kábelezni a Wiring nézeten, nem tudom kihúzni átkötni." A press on a pin always started a new cable, and only the cable's line near an end (a few pixels at the Stack's fit) moved it; nothing unplugged by hand. Now, as a patch cord is pulled by its plug: a press on an input that one cable meets grabs that cable by its end there (`pluggedCable`, ui/lib/plane-wiring.js), dropped on another input it is patched there, dropped where nothing is it is pulled out, every connection it stands for removed in one patch, one undo (`cableConnections`; a cable through the Stack's edge, all its edge pin's). A click on the input still selects the port. An output, or an input several cables meet, still starts a new cable (an output fans out). The owner, the same day: "unplug worked".

**2026-12-02, free jacks at Wiring** (operator). The owner, after unplugging the master's output and finding no way back: "lehessen a bekötéseket szerkeszteni, egyszerűen, megbízhatóan". Unplugged, the port lost its pin (the ports were derived from the connections only, the decision of 2026-11-03), and with it the Stack's edge pin, so nothing was left to drag from. Now `wiringModel` also gives every free signal port of an instrument's instances (one no connection names), after its connected ones, `connected: false`: a hollow pin of the package at Wiring, Control and Engine alike. A cable dragged from any pin and dropped beside the instruments (a channel, the Stack's edge, past it) lists what lies outside the Stack and fits (`chooseOutside`: an output's free targets such as `out.l` and `out.r`, an input's sources); each pick is one connection, one undo. Checked headless on a copy of `projects/studio-poly` with the master unplugged: `limiter.out` dragged out twice, `out.l` and `out.r` picked, and the project file came back identical to the committed one.

## Note (2026-12-26): cabling refined, and every edit's way back *(operator)*
From the analysis of 2026-12-26 (measured at the Stack's fit, 0.21×, on `projects/studio-poly`: a pin 2.1 px, its label 3.2 px, 31 of 48 pins free; magnified, a cable's far end off the stage). **The plane scrolls under a drag** within 48 px of the stage's edge, up to 900 px a second (`edgeScroll`), for a Setup cable too. **Free pins are quiet** at Wiring (a quarter of their opacity, no label) until their instrument is under the pointer or selected, or a cable is being drawn; they are hit as before. **A pin is named beside the pointer** at every zoom, also while a cable is dragged: the drop lands on the pin named. A cable's end dropped on an instrument's box lists the pins it fits, as a new cable did. **Ways back:** an empty Stack has Remove Stack, an instrument moves between Stacks (Move to Stack …; it lands last there), and the plane's Undo and Redo work at the Setup and the Stack too. The schematic's Reset layout offers Put back until something else is said; the app's Window ▸ Reset Layout asks first. A control of several addresses (a 2D input) keeps the others when one leg is moved at the Engine; at Control, where one via stands for them all, the move is refused with the reason. **Not covered:** Import Stack… and Make Own Copy write more than one file and are not in the plane's history. `scripts/browser-edits.mjs` checks the cable and Stack edits in a headless Chrome (CI).

**2026-12-26, the plane's class in parts** (operator). `ui/controls/plane.js` had grown to 4 415 lines. It keeps the connection, the model, the front panels, the view, the wheel, the keys and the selection; the Setup, Wiring, Control and Engine levels, the menu, the cabling and the edits are parts of the same class in `ui/controls/plane/` (`withParts`: a method in two parts is an error), moved unchanged. Every level's drawing of `projects/studio-poly`, element by element with its attributes, was the same before and after. `ui/controls/class-parts.test.js` holds each file to importing what it names. The same day, with every source file brought under 1 000 lines (AGENTS.md "File length"), the view (`plane/view.js`) and the selection, the sidebar and the keys (`plane/side.js`) became parts too, and `<signal-schematic>`, the panel editor and the piano roll were written in parts the same way.
