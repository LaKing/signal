//! The tools, with their schemas and what they need.

use serde_json::json;

use super::control::{commit, ramp_parameter, revert, set_parameter, transport, trigger};
use super::look::{describe_instance, graph, modules, project_info, read_file, stats};
use super::metering::{meter, read_stream, scope};
use super::patching::{
    patch_tool, schematic_move, slot_add, slot_group, slot_inside, slot_interface, slot_load,
    slot_make, slot_map, slot_ungroup, slot_unload, slot_voices, vendor_tool, write_file,
    write_panel, write_pattern,
};
use super::rendering::{check, library, render, ui_check};
use super::sessions::{replay, session_start, session_stop};
use super::snapshots::{
    snapshot_delete, snapshot_exclude, snapshot_list, snapshot_move, snapshot_restore,
    snapshot_save, snapshot_transition, snapshot_undo,
};
use super::{Group, Tool, none, object};

pub(super) const TOOLS: &[Tool] = &[
    // Inspect.
    Tool {
        name: "project_info",
        group: Group::Inspect,
        description: "What is playing: the project's name, folder, sample rate, frame and plan version, its controls (top-level parameters with ranges and live values), how this server runs (in process or attached, driver, --max-gain, --read-only), each file's SHA-256 (the `base` a patch or write names), and each std.audio_out gain with whether it is modulated or above the ceiling.",
        schema: none,
        run: project_info,
    },
    Tool {
        name: "graph",
        group: Group::Inspect,
        description: "The project's structure as written, not flattened: instances with their ports and parameters, connections with their scales and converters, every composite's inside, the schematic positions, and `files` (each file's SHA-256, the `base` of a patch). `level`: only the top level (\"\") or one composite.",
        schema: || {
            object(
                json!({"level": {"type": "string", "description": "\"\" for the top level, else a composite's name"}}),
                &[],
            )
        },
        run: graph,
    },
    Tool {
        name: "modules",
        group: Group::Inspect,
        description: "The module types an instance can be added from: std primitives (with their formula, ports, parameters and ranges, category), the project's composites and the built-in library's (`lib.*`). `category` or `query` (a substring of the name or description) narrows the list.",
        schema: || {
            object(
                json!({"category": {"type": "string"}, "query": {"type": "string"}}),
                &[],
            )
        },
        run: modules,
    },
    Tool {
        name: "describe_instance",
        group: Group::Inspect,
        description: "One instance of the running project (address like `/osc` or `/drums/kick`): every primitive at or inside it with its ports and parameters (kind, unit, range, default, base), its controls, and its entry in the graph.",
        schema: || object(json!({"address": {"type": "string"}}), &["address"]),
        run: describe_instance,
    },
    Tool {
        name: "read_file",
        group: Group::Inspect,
        description: "A project text file and its SHA-256 (`base`): `project.toml`, `composites/<name>.toml`, `interfaces/<name>.toml`, `patterns/<name>.toml`, `ui/<name>.html` or `ui/schematic.toml`.",
        schema: || object(json!({"file": {"type": "string"}}), &["file"]),
        run: read_file,
    },
    Tool {
        name: "snapshot_list",
        group: Group::Inspect,
        description: "The project's snapshots (snapshots.toml, ADR 0041): each name with the values it holds (every top-level control's value, by address), and the file's `base`.",
        schema: none,
        run: snapshot_list,
    },
    Tool {
        name: "stats",
        group: Group::Inspect,
        description: "The server's counters: the frame, each client's dropped frames, evictions, meter/scope/vector/command overflows, clipped samples, writes.",
        schema: none,
        run: stats,
    },
    // Play and adjust.
    Tool {
        name: "set_parameter",
        group: Group::Adjust,
        description: "Sets a parameter live, as a panel knob does (clamped to its range): a control (`/out.gain`, `/drums.kick_decay`) or a plan parameter port. Not written to the file until `commit`. Answers once applied, with the effective frame.",
        schema: || {
            object(
                json!({"address": {"type": "string"}, "value": {"type": "number"}}),
                &["address", "value"],
            )
        },
        run: set_parameter,
    },
    Tool {
        name: "ramp_parameter",
        group: Group::Adjust,
        description: "Ramps a parameter live to `to` over `ms` milliseconds (or `frames`; default 5 ms), clamped to its range.",
        schema: || {
            object(
                json!({"address": {"type": "string"}, "to": {"type": "number"}, "ms": {"type": "number", "minimum": 0}, "frames": {"type": "integer", "minimum": 0}}),
                &["address", "to"],
            )
        },
        run: ramp_parameter,
    },
    Tool {
        name: "trigger",
        group: Group::Adjust,
        description: "Sends a trigger to an event input of the running plan (`/env.trigger`).",
        schema: || object(json!({"address": {"type": "string"}}), &["address"]),
        run: trigger,
    },
    Tool {
        name: "transport",
        group: Group::Adjust,
        description: "`stop` stops the run; `start` plays the project again from frame 0 from its files; `tempo` sets (or with `ms`, ramps) the project's tempo: every top-level control that reaches the `bpm` of a std.transport or std.playhead (lib.transport's `/transport.bpm`) and that no connection drives, all of them together.",
        schema: || {
            object(
                json!({"action": {"type": "string", "enum": ["start", "stop", "tempo"]}, "bpm": {"type": "number"}, "ms": {"type": "number", "minimum": 0}}),
                &["action"],
            )
        },
        run: transport,
    },
    Tool {
        name: "commit",
        group: Group::Adjust,
        description: "Writes a control's value into project.toml (only that key changes; atomic), as the panel's commit does: `value` (default: its live value), or null to remove the key (back to the default).",
        schema: || {
            object(
                json!({"address": {"type": "string"}, "value": {"type": ["number", "null"]}}),
                &["address"],
            )
        },
        run: commit,
    },
    Tool {
        name: "revert",
        group: Group::Adjust,
        description: "Drops a parameter's unsaved live value: each of its ports gets the file's value again.",
        schema: || object(json!({"address": {"type": "string"}}), &["address"]),
        run: revert,
    },
    Tool {
        name: "snapshot_save",
        group: Group::Adjust,
        description: "Saves the live value of every top-level control (as `project_info.controls` lists them: the base, never a modulated signal) under `name` (1 to 64 characters, trimmed; spaces and accents are fine) in snapshots.toml. A name in use is refused unless `overwrite` is true.",
        schema: || {
            object(
                json!({"name": {"type": "string"}, "overwrite": {"type": "boolean"}}),
                &["name"],
            )
        },
        run: snapshot_save,
    },
    Tool {
        name: "snapshot_restore",
        group: Group::Adjust,
        description: "Restores the snapshot `name`: first the values playing now of every control in snapshots become the undo snapshot (snapshot_undo); then its values are written into project.toml as one change, where `commit` writes them, and sent live as a commit sends them (clamped to each control's range). Entries whose instance or parameter is gone, or whose control is left out of snapshots, are skipped and listed (`skipped`, reason `excluded` for the latter), clamped ones listed (`clamped`); controls the snapshot does not name are left alone. Refused, as `commit` is, when a gain would go above --max-gain.",
        schema: || {
            object(
                json!({"name": {"type": "string"}, "transitionMs": {"type": "integer", "minimum": 0, "maximum": 60000}}),
                &["name"],
            )
        },
        run: snapshot_restore,
    },
    Tool {
        name: "snapshot_undo",
        group: Group::Adjust,
        description: "Restores the undo snapshot: the values the last snapshot_restore (or snapshot_undo) replaced, written and sent as a restore is; the values it replaces become the undo snapshot, so a second undo redoes. Gain-guarded as a restore. `snapshot_list.undo` says whether there is one.",
        schema: || {
            object(
                json!({"transitionMs": {"type": "integer", "minimum": 0, "maximum": 60000}}),
                &[],
            )
        },
        run: snapshot_undo,
    },
    Tool {
        name: "snapshot_exclude",
        group: Group::Adjust,
        description: "Leaves a control (`/instance.parameter`, a top-level parameter) out of snapshots (`exclude`: true, the default) or puts it back (false): its name in the instance's `snapshot_exclude` in project.toml. Not a parameter value: nothing plays differently. `project_info.controls[].inSnapshots` shows it.",
        schema: || {
            object(
                json!({"address": {"type": "string"}, "exclude": {"type": "boolean"}}),
                &["address"],
            )
        },
        run: snapshot_exclude,
    },
    Tool {
        name: "snapshot_transition",
        group: Group::Adjust,
        description: "Sets the snapshot transition time (ADR 0041 §10): `ms`, 0 to 60000, how long a restore or undo moves each continuous control to its value (stepped ones switch at the start; 0: at once, as before). Kept as `transition_ms` in snapshots.toml; snapshot_restore and snapshot_undo take `transitionMs` to override it once.",
        schema: || {
            object(
                json!({"ms": {"type": "integer", "minimum": 0, "maximum": 60000}}),
                &["ms"],
            )
        },
        run: snapshot_transition,
    },
    Tool {
        name: "snapshot_move",
        group: Group::Adjust,
        description: "Moves the snapshot `name` to place `to` (0-based; past the end: the last place) in the list's order, which snapshots.toml keeps as `order` (ADR 0041 §9). Replies with the list in its new order.",
        schema: || {
            object(
                json!({"name": {"type": "string"}, "to": {"type": "integer", "minimum": 0}}),
                &["name", "to"],
            )
        },
        run: snapshot_move,
    },
    Tool {
        name: "snapshot_delete",
        group: Group::Adjust,
        description: "Deletes the snapshot `name` from snapshots.toml.",
        schema: || object(json!({"name": {"type": "string"}}), &["name"]),
        run: snapshot_delete,
    },
    // Edit the graph.
    Tool {
        name: "patch",
        group: Group::Patch,
        description: "Edits one level's file as text, as the schematic does, applied live by the reload: ops `instance.add` {name, module, params?, x?, y?}, `instance.remove` {name}, `connection.add` {from, to, scale?} (\"inst.port\", no leading /), `connection.remove` {from, to}, `connection.scale` {from, to, scale}, the slot ops `slot.add`, `slot.load`, `slot.unload`, `slot.map`, `slot.interface`, `slot.inside` (as the slot_* tools), and, at a composite level, `export.connect` and `export.disconnect` {role: input|output|parameter, name, port: \"inst.port\"} (a frame pin wired to an inner port). `level`: \"\" (project.toml, default) or a composite. `base`: the file's SHA-256 from graph.files (default: the current one). The reply's `inverse` undoes it.",
        schema: || {
            object(
                json!({"level": {"type": "string"}, "base": {"type": "string"}, "ops": {"type": "array", "minItems": 1, "items": {"type": "object"}}}),
                &["ops"],
            )
        },
        run: patch_tool,
    },
    Tool {
        name: "schematic_move",
        group: Group::Patch,
        description: "Moves instances in the schematic (ui/schematic.toml, presentation only): `instance`, `x`, `y`, or `moves` [{instance, x, y}], at `level` (\"\" default).",
        schema: || {
            object(
                json!({"level": {"type": "string"}, "instance": {"type": "string"}, "x": {"type": "number"}, "y": {"type": "number"}, "moves": {"type": "array", "items": {"type": "object"}}}),
                &[],
            )
        },
        run: schematic_move,
    },
    Tool {
        name: "vendor",
        group: Group::Patch,
        description: "Copies a built-in library composite (`lib.<name>`, see `library`) and the library composites it uses into the project's composites/ as its own text, and points the project's references at the copies. `as`: the copy's name.",
        schema: || {
            object(
                json!({"composite": {"type": "string"}, "as": {"type": "string"}}),
                &["composite"],
            )
        },
        run: vendor_tool,
    },
    Tool {
        name: "slot_add",
        group: Group::Patch,
        description: "Adds a slot (ADR 0037): an instance whose ports are its own interface, `slot` a template name (\"lib.voice\", \"lib.instrument\", \"lib.deck\", or interfaces/<name>.toml's \"<name>\") or a table {inputs, outputs, parameters, from?, remove?} (absent: {}), `load` its content (a module, or a project path such as \"../studio\" inside a --load-root). `x`, `y`: its schematic position; `level` as patch.",
        schema: || {
            object(
                json!({"name": {"type": "string"}, "slot": {"type": ["string", "object"]}, "load": {"type": "string"}, "x": {"type": "number"}, "y": {"type": "number"}, "level": {"type": "string"}, "base": {"type": "string"}}),
                &["name"],
            )
        },
        run: slot_add,
    },
    Tool {
        name: "slot_load",
        group: Group::Patch,
        description: "Loads content into a slot, or replaces what it holds (ADR 0037 §6-7): `load` a module reference or a project path (inside the project's folder or a --load-root). Without `map`/`set` the slot keeps the entries the new content accepts and removes the rest (the reply's `notes` say which); with them they replace the slot's. Until ADR 0037 phase 2, a Load or Replace is one ordinary structural edit (the added instances fade in; no unload-then-load sequencing).",
        schema: || {
            object(
                json!({"slot": {"type": "string"}, "load": {"type": "string"}, "map": {"type": "object"}, "set": {"type": "object"}, "level": {"type": "string"}, "base": {"type": "string"}}),
                &["slot", "load"],
            )
        },
        run: slot_load,
    },
    Tool {
        name: "slot_unload",
        group: Group::Patch,
        description: "Empties a slot (removes its `load`, and a project's `seed`; `map` and `set` stay for the next load). The host's wires on it stay and read 0.",
        schema: || {
            object(
                json!({"slot": {"type": "string"}, "level": {"type": "string"}, "base": {"type": "string"}}),
                &["slot"],
            )
        },
        run: slot_unload,
    },
    Tool {
        name: "slot_map",
        group: Group::Patch,
        description: "Writes a slot's `map`: slot port or parameter -> the content's port or parameter name, or false (deliberately unmatched); {} removes it.",
        schema: || {
            object(
                json!({"slot": {"type": "string"}, "map": {"type": "object"}, "level": {"type": "string"}, "base": {"type": "string"}}),
                &["slot", "map"],
            )
        },
        run: slot_map,
    },
    Tool {
        name: "slot_voices",
        group: Group::Patch,
        description: "Writes a slot's `voices` (ADR 0044): a count from 1 to 64 makes it polyphonic (its content copied per voice, notes into its `alloc` port spread over them, outputs summed), {count, legato, sleep} with the allocator's legato and sleeping voices (default true: only sounding voices are computed), null makes it mono again. Adding or removing voices is a Replace live; a change of the count an ordinary edit. Judged by the gain guard like any patch.",
        schema: || {
            object(
                json!({"slot": {"type": "string"}, "voices": {"anyOf": [{"type": "integer", "minimum": 1, "maximum": 64}, {"type": "object", "properties": {"count": {"type": "integer", "minimum": 1, "maximum": 64}, "legato": {"type": "boolean"}, "sleep": {"type": "boolean"}}, "required": ["count"]}, {"type": "null"}]}, "level": {"type": "string"}, "base": {"type": "string"}}),
                &["slot", "voices"],
            )
        },
        run: slot_voices,
    },
    Tool {
        name: "slot_interface",
        group: Group::Patch,
        description: "Edits a slot's interface: `add` [{name, role: input|output|parameter, shape?, rate?, kind?, unit?, range?, group?, auto?}] (`auto: true`: a port typed by its connections, ADR 0045, the fields given pinned), `remove` [names] (a wired port is refused unless `removeWires`), `rename` {old: new} (the level's wires, exports, `map` keys and panel bindings follow), `retype` [{name, ...fields, unpin?}] (`unpin`: [shape|rate|kind|unit|range] become inferred; a typed port becomes auto with the rest pinned), or alone `detach` (write the template's ports inline) or `template` (set the interface to that template).",
        schema: || {
            object(
                json!({"slot": {"type": "string"}, "add": {"type": "array", "items": {"type": "object"}}, "remove": {"type": "array", "items": {"type": "string"}}, "rename": {"type": "object"}, "retype": {"type": "array", "items": {"type": "object"}}, "removeWires": {"type": "boolean"}, "detach": {"type": "boolean"}, "template": {"type": "string"}, "level": {"type": "string"}, "base": {"type": "string"}}),
                &["slot"],
            )
        },
        run: slot_interface,
    },
    Tool {
        name: "slot_inside",
        group: Group::Patch,
        description: "Makes a slot's own inside (ADR 0037, editable insides): composites/<name>.toml (default <slot>_inside, or <level>_<slot>_inside), `inside_of` naming the slot, made from what it holds (nothing: an empty inside; a project or library composite: a copy; a primitive: wrapped in a composite), its exports named after the slot's ports; the slot then loads it and its `map` goes. The plan does not change (a wrapped primitive moves one level down). A project in a slot is not copied. Then edit the inside with patch at `level` <name> (instance.*, connection.*, and export.connect/export.disconnect {role, name, port} to wire its frame).",
        schema: || {
            object(
                json!({"slot": {"type": "string"}, "name": {"type": "string"}, "level": {"type": "string"}, "base": {"type": "string"}}),
                &["slot"],
            )
        },
        run: slot_inside,
    },
    Tool {
        name: "slot_ungroup",
        group: Group::Patch,
        description: "Ungroups a slot (ADR 0046 §8): the plain instance of what it loads again (`module`, or `project` for a project path), a module's `set` values written as its parameter values, its part's controls moved back into ui/main.html in the slot card's place (binds made absolute) and the part removed. Refused, with the reason, for an empty slot, its own inside, a `map`, a template, `voices`, or an interface port the content lacks.",
        schema: || {
            object(
                json!({"slot": {"type": "string"}, "level": {"type": "string"}, "base": {"type": "string"}}),
                &["slot"],
            )
        },
        run: slot_ungroup,
    },
    Tool {
        name: "slot_group",
        group: Group::Patch,
        description: "Group into slot (ADR 0046): makes instance `instance` a slot that loads what it held, with the same names (`module = \"x\"` becomes `slot = { … }, load = \"x\"`; `project = \"…\"` becomes `load = \"…\"`, `seed` and `set` kept), its interface every port a wire, an export or a panel binding names (auto, `{}`) and every parameter it sets or a wire, export or binding names. The plan does not change. At the top level the main panel's controls on the instance (all, or those of `controls`, their indexes among ui/main.html's controls) move into the slot's part, ui/parts/<instance>.html, their binds made relative, and the open slot card takes their place. An instance with `pattern` or `gpu`, or a slot, is refused. The reply's `inverse` undoes it, files included.",
        schema: || {
            object(
                json!({"instance": {"type": "string"}, "controls": {"type": "array", "items": {"type": "integer"}}, "level": {"type": "string"}, "base": {"type": "string"}}),
                &["instance"],
            )
        },
        run: slot_group,
    },
    Tool {
        name: "slot_make",
        group: Group::Patch,
        description: "Make instrument (ADR 0051 §5): top-level module instances `instances` move into a new slot `slot`'s own inside (composites/<slot>_inside.toml) with the connections among them; every connection across the boundary goes through an auto port of the slot's interface (`<instance>_<port>`) and an export of the same name; the slot takes the first instance's place with `seed = \"run\"`, so random streams and the audio stay the same (addresses and the log change). The main panel's controls on them move into ui/parts/<slot>.html with their binds unchanged (they name the instances inside the slot), the open slot card in their place. Slots, includes, device slots and instances with `gpu` are refused (a `pattern` moves along). The reply's `inverse` undoes every file byte for byte.",
        schema: || {
            object(
                json!({"slot": {"type": "string"}, "instances": {"type": "array", "items": {"type": "string"}, "minItems": 1}, "base": {"type": "string"}}),
                &["slot", "instances"],
            )
        },
        run: slot_make,
    },
    // Edit text.
    Tool {
        name: "write_pattern",
        group: Group::Text,
        description: "Replaces patterns/<name>.toml (a notes or steps pattern, project-format.md §12) with `text`; applied live, a playing loop keeping its position. `base`: the SHA-256 it was read with (read_file), or null for a new pattern; a `conflict` returns the current text.",
        schema: || {
            object(
                json!({"name": {"type": "string"}, "text": {"type": "string"}, "base": {"type": ["string", "null"]}}),
                &["name", "text", "base"],
            )
        },
        run: write_pattern,
    },
    Tool {
        name: "write_panel",
        group: Group::Text,
        description: "Replaces the content of the one <signal-panel> element of ui/<file> (default main.html) with `html` (the panel whitelist: controls, cards, rows, headings, text; a card's place=\"x y w h\" on the plate); every byte outside it is kept. `base`: the file's SHA-256, or null for a main.html that does not exist yet. `plate` (ADR 0047): \"W H\" sets the plate's size in plate units (8 px) on <signal-panel>, null removes it, absent keeps it.",
        schema: || {
            object(
                json!({"file": {"type": "string"}, "html": {"type": "string"}, "base": {"type": ["string", "null"]}, "plate": {"type": ["string", "null"]}}),
                &["html", "base"],
            )
        },
        run: write_panel,
    },
    Tool {
        name: "write_file",
        group: Group::Text,
        description: "Replaces a project file with `text`: project.toml, composites/<name>.toml or interfaces/<name>.toml (a slot interface template; null `base` creates one) or patterns/<name>.toml. Checked as a reload would load it, written atomically, applied live. `base`: the SHA-256 it was read with (read_file); a `conflict` returns the current text.",
        schema: || {
            object(
                json!({"file": {"type": "string"}, "text": {"type": "string"}, "base": {"type": ["string", "null"]}}),
                &["file", "text", "base"],
            )
        },
        run: write_file,
    },
    // Observe.
    Tool {
        name: "meter",
        group: Group::Observe,
        description: "Levels over `window_ms` (default 500): the audio sink's output channels (`source`: output, default, or input), per channel peak and RMS, linear and dBFS; or with `ports`, signal outputs read through scope streams at 4800 points/s (a decimated capture: its peak can read below the true sample peak; window at least 54 ms).",
        schema: || {
            object(
                json!({"source": {"type": "string", "enum": ["output", "input"]}, "ports": {"type": "array", "items": {"type": "string"}, "maxItems": 8}, "window_ms": {"type": "number", "minimum": 1, "maximum": 10000}}),
                &[],
            )
        },
        run: meter,
    },
    Tool {
        name: "scope",
        group: Group::Observe,
        description: "A window of a signal output (`/osc.out`) or input (`/out.l`) as numbers: `rate` points per second (default 4800) over `window_ms` (default 200; at least 256/rate s, a stream's block), returned downsampled to `points` (default 256, at most 1024), with peak and RMS.",
        schema: || {
            object(
                json!({"port": {"type": "string"}, "rate": {"type": "number", "minimum": 1}, "window_ms": {"type": "number", "minimum": 1, "maximum": 10000}, "points": {"type": "integer", "minimum": 1, "maximum": 1024}}),
                &["port"],
            )
        },
        run: scope,
    },
    Tool {
        name: "read_stream",
        group: Group::Observe,
        description: "The sequencers' playheads: every std.step_seq8 `step` (0..255) and std.note_seq `position` (beats) output, or the signal outputs in `ports`, read over `window_ms` (default 1000; at least 256/rate s) at `rate` points per second (default 512): first, last, minimum and maximum, with the frame and each std.transport's and std.playhead's bpm.",
        schema: || {
            object(
                json!({"ports": {"type": "array", "items": {"type": "string"}, "maxItems": 8}, "rate": {"type": "number", "minimum": 1}, "window_ms": {"type": "number", "minimum": 1, "maximum": 10000}}),
                &[],
            )
        },
        run: read_stream,
    },
    Tool {
        name: "render",
        group: Group::Render,
        description: "Renders the project's files as they are now, offline (never played): `seconds` (default 2, at most 600). Returns the metrics, the manifest's hashes and the path of audio.wav, written under the server's --out folder. Unsaved live values are not in the files, so not in the render.",
        schema: || {
            object(
                json!({"seconds": {"type": "number", "minimum": 0, "maximum": 600}, "seed": {"type": "integer", "minimum": 0}}),
                &[],
            )
        },
        run: render,
    },
    // Checks and library.
    Tool {
        name: "ui_check",
        group: Group::Check,
        description: "Checks the project's panels (ui/*.html): every bind names a port of the plan whose kind and shape fit its control (`signal ui check`).",
        schema: none,
        run: ui_check,
    },
    Tool {
        name: "check",
        group: Group::Check,
        description: "Loads and plans the project's files as they are now: ok, or every diagnostic (file:line:column), and the plan's warnings.",
        schema: none,
        run: check,
    },
    Tool {
        name: "library",
        group: Group::Check,
        description: "The built-in library (`lib.*` composites): each with its category, description, content hash, ports and parameters, and the library's version and changelog.",
        schema: none,
        run: library,
    },
    // Sessions.
    Tool {
        name: "session_start",
        group: Group::Session,
        description: "Starts recording a session (docs/session-format.md): the project plays again from frame 0, recording every edit. Refused while parameters are unsaved, unless `discard` (their live values are lost).",
        schema: || object(json!({"discard": {"type": "boolean"}}), &[]),
        run: session_start,
    },
    Tool {
        name: "session_stop",
        group: Group::Session,
        description: "Ends the recorded run: the session and the audio it played are written under --out, and the project plays again (not recording).",
        schema: none,
        run: session_stop,
    },
    Tool {
        name: "replay",
        group: Group::Session,
        description: "Replays a recorded session offline (default: the last one) and checks it: `identical` is true when the replay succeeds and its audio hash equals the recorded run's.",
        schema: || object(json!({"session": {"type": "string"}}), &[]),
        run: replay,
    },
];
