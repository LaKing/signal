//! The parameter panel (GUI b, ADR 0013) without a window: the project's
//! top-level instances and their parameters, built from the project's files
//! and plan, with the effective values the runner reports.
//!
//! Only a top-level instance's own parameters are editable: a primitive's
//! declared parameters, or the parameters a composite exports. Their value
//! is written into that instance's entry in `project.toml`'s `[instances]`.
//! Parameters inside a composite are shown read-only: their values are in
//! the composite's file, and writing one there would change every instance
//! of that composite, not just this one.

use std::collections::BTreeMap;

use signal_core::{ParameterDescriptor, PortAddress, Snap};
use signal_engine::ParameterValue;
use signal_project::Diagnostic;

mod build;
#[cfg(test)]
mod tests;
mod write;

pub use build::snap_to;
pub use write::{
    ProjectWriteError, WriteEdit, Written, after_write, after_write_all, write_file,
    write_files_under, write_project, write_project_all, write_project_chosen,
    write_project_chosen_locked, write_project_chosen_under,
};

/// The ramp a dragged value moves along, against zipper noise.
pub const RAMP_MS: f64 = 5.0;

/// [`RAMP_MS`] in frames at `rate`.
pub fn ramp_frames(rate: u32) -> u64 {
    (f64::from(rate) * RAMP_MS / 1000.0).round() as u64
}

/// One parameter as the window shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct ParameterView {
    /// The parameter's name: on the instance (`kick_decay`), or for one
    /// inside a composite its path below the instance (`kick/amp_env.decay_ms`).
    pub name: String,
    /// Its unit, if any.
    pub unit: Option<&'static str>,
    /// Its range: the slider's ends.
    pub min: f64,
    /// The range's upper end.
    pub max: f64,
    /// The value without a key in the file.
    pub default: f64,
    /// The base: the value being dragged, else the file's, else the default.
    pub base: f64,
    /// Whether `project.toml` sets it (always false inside a composite).
    pub in_file: bool,
    /// The value the module receives (base and modulation, clamped), from
    /// the runner while playing.
    pub effective: Option<f64>,
    /// Whether a connection modulates it, so the effective value differs
    /// from the base.
    pub modulated: bool,
    /// Whether the panel may write it (top-level parameters only).
    pub editable: bool,
    /// ADR 0041 §8: whether it goes into snapshots (not named in its
    /// instance's `snapshot_exclude`); false inside a composite.
    pub in_snapshots: bool,
    /// ADR 0043: its value set (each value and its name), for a discrete
    /// parameter: a selector instead of a slider; `None` for a continuous one.
    pub values: Option<Vec<(f64, String)>>,
    /// ADR 0043: how a value between `values`' entries is read (and snapped).
    pub snap: Snap,
}

/// One top-level instance.
#[derive(Clone, Debug, PartialEq)]
pub struct InstanceView {
    /// Its name in `[instances]`.
    pub name: String,
    /// Its module reference.
    pub module: String,
    /// Its own parameters (for a composite, the exported ones), editable.
    pub parameters: Vec<ParameterView>,
    /// For a composite, the parameters of the primitives inside it, read-only.
    pub inner: Vec<ParameterView>,
}

/// A parameter and where its value goes.
#[derive(Clone, Debug)]
struct Row {
    view: ParameterView,
    /// The primitive parameters it sets: one, or an export's fan-out.
    ports: Vec<PortAddress>,
    /// Each port's own value without this parameter in `project.toml`.
    defaults: Vec<f64>,
    /// Whether a port it sets is stepped ([`stepped`]).
    stepped: bool,
    /// The value `project.toml` holds, as written: `view.base` is what it
    /// plays as, corrected when it lies outside the range or value set.
    written: Option<f64>,
}

/// Whether a parameter is stepped, so a snapshot transition (ADR 0041 §10)
/// switches it at once instead of moving it through the values between:
/// exactly when it has a value set (ADR 0043: a filter's `mode`, an
/// oscillator's `shape`, a buffer's `interp`, a gate's on/off); every other
/// parameter is continuous. A composite's export is stepped when it has a
/// value set of its own or takes its target's.
pub fn stepped(d: &ParameterDescriptor) -> bool {
    d.values.is_some_and(|values| !values.is_empty())
}

#[derive(Clone, Debug)]
struct Instance {
    name: String,
    module: String,
    /// The module's parameters in declared order, for where a new key goes.
    order: Vec<String>,
    parameters: Vec<Row>,
    inner: Vec<Row>,
}

/// The panel's state: the instances of the project last loaded or written,
/// and the values being dragged.
#[derive(Clone, Debug, Default)]
pub struct Panel {
    instances: Vec<Instance>,
    /// The project's patterns (`patterns/<name>.toml`) and their kinds, for
    /// the pattern controls' check.
    patterns: Vec<(String, &'static str)>,
    /// ADR 0035 §10: each top-level include's patterns by their names in
    /// it, for its panel's check.
    include_patterns: BTreeMap<String, Vec<(String, &'static str)>>,
    /// The values being dragged (each send carries the latest value to all
    /// of a parameter's ports, so only the latest send says what they hold).
    drags: BTreeMap<(String, String), Drag>,
    /// ADR 0042, 0043: the plan's warnings of values it corrected (in any
    /// file), not yet located in the project's folder.
    corrected: Vec<Diagnostic>,
    /// ADR 0037 §7: each top-level slot's input and output (`/fx.y`), and
    /// the plan port a binding on it reaches through the match, or why it
    /// is inactive (the slot empty, the port unmatched).
    slot_ports: BTreeMap<String, SlotPort>,
    /// ADR 0037 §7: the top-level slots' names.
    slots: Vec<String>,
    /// ADR 0046 §3: every slot's interface (its ports' and parameters'
    /// names), by the slot as its resolution names it (`/synth`, `rack/fx`).
    slot_interfaces: BTreeMap<String, Vec<String>>,
    /// ADR 0046 §2–3: each slot's part key (`synth`, `rack.fx`) and the
    /// roots it is rendered at (`/synth`; each instance of `rack`'s `/fx`).
    part_roots: BTreeMap<String, Vec<String>>,
    /// ADR 0046 §9: the project interface template each slot's interface
    /// starts from (`from`, not a library one), by the slot's part key.
    slot_templates: BTreeMap<String, String>,
    /// ADR 0044 §6: the allocators of the polyphonic slots (`/pad/alloc`),
    /// whose parameters are structure, set only by writing `voices`.
    allocators: Vec<String>,
}

/// What a binding on a slot's port reaches (ADR 0037 §7).
#[derive(Clone, Debug, PartialEq)]
pub enum SlotPort {
    /// The plan port behind the matched content port.
    Port(PortAddress),
    /// Nothing, and why: the binding is inactive, not an error.
    Inactive(String),
}

/// A control whose value in `project.toml` lies outside its range or value
/// set: it plays as `to` ("corrected on load"); the next Save, or a write
/// of it, writes `to`. It does not count as edited or unsaved.
#[derive(Clone, Debug, PartialEq)]
pub struct Correction {
    /// The top-level instance.
    pub instance: String,
    /// Its parameter.
    pub parameter: String,
    /// The value the file holds.
    pub from: f64,
    /// The value that plays.
    pub to: f64,
}

/// A parameter's live value that the file may not hold: the latest value
/// sent (dragged, or set by a client), whether the Controller took it for
/// every port, and the last value the Controller took for every port.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drag {
    /// The latest value sent.
    pub value: f64,
    /// Whether the Controller took it for every port (and no runner refused
    /// it since).
    pub sent: bool,
    /// The last value the Controller took for every port: `value` when the
    /// Controller took it, else the one before (the file's when there was
    /// none). A runner refusing it afterwards ([`Panel::unsend`]) leaves it.
    /// It is `describe`'s `base`.
    pub applied: f64,
}

impl Panel {
    /// ADR 0044 §6: whether `instance` is a polyphonic slot's allocator,
    /// whose parameters no control or `set` reaches (`voices` sets them).
    pub fn is_allocator(&self, instance: &str) -> bool {
        self.allocators.iter().any(|a| a == instance)
    }

    /// ADR 0046 §3: the names of slot `slot`'s interface (`/synth`,
    /// `rack/fx`); `None` for no such slot.
    pub fn slot_interface(&self, slot: &str) -> Option<&[String]> {
        self.slot_interfaces.get(slot).map(Vec::as_slice)
    }

    /// ADR 0046 §2: where the part `key` is rendered (`/synth`; each
    /// instance of a composite's slot); `None` when no slot has that key.
    pub fn part_roots(&self, key: &str) -> Option<&[String]> {
        self.part_roots.get(key).map(Vec::as_slice)
    }

    /// ADR 0046 §9: the project interface template the slot of part key
    /// `key` starts from, if any (a library template is none).
    pub fn slot_template(&self, key: &str) -> Option<&str> {
        self.slot_templates.get(key).map(String::as_str)
    }

    /// ADR 0046 §9: the part keys of the slots from project template
    /// `name`, in order.
    pub fn template_slots(&self, name: &str) -> Vec<&str> {
        self.slot_templates
            .iter()
            .filter(|(_, from)| *from == name)
            .map(|(key, _)| key.as_str())
            .collect()
    }

    /// ADR 0046 §2: the slots' part keys, in order.
    pub fn part_keys(&self) -> impl Iterator<Item = &str> {
        self.part_roots.keys().map(String::as_str)
    }

    /// ADR 0037 §7: whether `name` is a top-level slot, loaded or empty.
    pub fn is_slot(&self, name: &str) -> bool {
        let prefix = format!("/{name}.");
        self.slots.iter().any(|s| s == name)
            || self.slot_ports.keys().any(|k| k.starts_with(&prefix))
    }

    /// ADR 0037 §7: what a binding on the slot port `address` (`/fx.y`)
    /// reaches; `None` when it is no top-level slot's input or output.
    pub fn slot_port(&self, address: &str) -> Option<&SlotPort> {
        self.slot_ports.get(address)
    }

    /// ADR 0042, 0043: the controls whose `project.toml` value plays
    /// corrected ("corrected on load"), in the panel's order.
    pub fn corrections(&self) -> Vec<Correction> {
        let mut list = Vec::new();
        // An own inside's instance (`synth/vcf`, ADR 0046 §4) is corrected
        // in its file by hand: Save writes `project.toml` only.
        for i in self.instances.iter().filter(|i| !i.name.contains('/')) {
            for row in &i.parameters {
                // As the plan compares (`-0` is `0`: no warning, no correction).
                if let Some(from) = row.written
                    && from != row.view.base
                {
                    list.push(Correction {
                        instance: i.name.clone(),
                        parameter: row.view.name.clone(),
                        from,
                        to: row.view.base,
                    });
                }
            }
        }
        list
    }

    /// ADR 0042, 0043: the plan's warnings of the values it corrected, in
    /// any of the project's files (relative to its folder).
    pub fn corrected_warnings(&self) -> &[Diagnostic] {
        &self.corrected
    }

    /// The editable parameter `parameter` of `instance`: its primitive
    /// parameters with their own defaults, and the module's parameter order.
    pub fn target(&self, instance: &str, parameter: &str) -> Option<Target> {
        let i = self.instances.iter().find(|i| i.name == instance)?;
        let row = i.parameters.iter().find(|r| r.view.name == parameter)?;
        Some(Target {
            ports: row.ports.clone(),
            defaults: row.defaults.clone(),
            min: row.view.min,
            max: row.view.max,
            order: i.order.clone(),
            values: row.view.values.clone(),
            snap: row.view.snap,
            stepped: row.stepped,
        })
    }

    /// ADR 0041 §8: whether the control `parameter` of `instance` goes into
    /// snapshots; `None` for no such control.
    pub fn in_snapshots(&self, instance: &str, parameter: &str) -> Option<bool> {
        let i = self.instances.iter().find(|i| i.name == instance)?;
        let row = i.parameters.iter().find(|r| r.view.name == parameter)?;
        Some(row.view.in_snapshots)
    }

    /// Whether the panel has the top-level instance `instance`.
    pub fn has_instance(&self, instance: &str) -> bool {
        self.instances.iter().any(|i| i.name == instance)
    }

    /// Records the value being dragged, and whether the Controller took it.
    pub fn drag(&mut self, instance: &str, parameter: &str, value: f64, sent: bool) {
        let key = (instance.to_owned(), parameter.to_owned());
        let applied = match (sent, self.drags.get(&key)) {
            (true, _) => value,
            (false, Some(before)) => before.applied,
            (false, None) => self
                .file_base(instance, parameter)
                .map_or(value, |(base, _)| base),
        };
        self.drags.insert(
            key,
            Drag {
                value,
                sent,
                applied,
            },
        );
    }

    /// Ends a drag: its value, and whether its last send reached every port.
    pub fn release(&mut self, instance: &str, parameter: &str) -> Option<(f64, bool)> {
        self.drags
            .remove(&(instance.to_owned(), parameter.to_owned()))
            .map(|d| (d.value, d.sent))
    }

    /// The drag of `parameter` of `instance`, if any.
    pub fn dragged(&self, instance: &str, parameter: &str) -> Option<Drag> {
        self.drags
            .get(&(instance.to_owned(), parameter.to_owned()))
            .copied()
    }

    /// Every drag, by instance and parameter.
    pub fn drags(&self) -> impl Iterator<Item = (&(String, String), &Drag)> {
        self.drags.iter()
    }

    /// Puts a drag back as it was (a rebuilt panel keeps it).
    pub fn restore(&mut self, key: (String, String), drag: Drag) {
        self.drags.insert(key, drag);
    }

    /// A runner refused the send of `value` after the Controller took it:
    /// if that is still the latest value, it did not reach the ports.
    pub fn unsend(&mut self, instance: &str, parameter: &str, value: f64) {
        if let Some(drag) = self
            .drags
            .get_mut(&(instance.to_owned(), parameter.to_owned()))
            && drag.value.to_bits() == value.to_bits()
        {
            drag.sent = false;
        }
    }

    /// The file's value of an editable parameter as it plays (its default
    /// without a key; corrected when the file's lies outside its range or
    /// value set, ADR 0042, 0043), and whether the file sets it.
    pub fn file_base(&self, instance: &str, parameter: &str) -> Option<(f64, bool)> {
        let i = self.instances.iter().find(|i| i.name == instance)?;
        let row = i.parameters.iter().find(|r| r.view.name == parameter)?;
        Some((row.view.base, row.view.in_file))
    }

    /// Takes the instances of `other` (a reloaded or written project),
    /// keeping the drags in progress.
    pub fn replace(&mut self, other: Panel) {
        self.instances = other.instances;
        self.patterns = other.patterns;
        self.include_patterns = other.include_patterns;
        self.corrected = other.corrected;
        self.slot_ports = other.slot_ports;
        self.slots = other.slots;
        self.slot_interfaces = other.slot_interfaces;
        self.part_roots = other.part_roots;
        self.slot_templates = other.slot_templates;
    }

    /// The kind of the project's pattern `name` (`patterns/<name>.toml`), if
    /// it has one.
    pub fn pattern_kind(&self, name: &str) -> Option<&'static str> {
        self.patterns
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, kind)| *kind)
    }

    /// The kind of pattern `name` of the project the top-level instance
    /// `key` includes (ADR 0035 §10), if it has one.
    pub fn include_pattern_kind(&self, key: &str, name: &str) -> Option<&'static str> {
        self.include_patterns
            .get(key)?
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, kind)| *kind)
    }

    /// What the window draws, with the effective `values` the runner reported.
    pub fn view(&self, values: &BTreeMap<PortAddress, ParameterValue>) -> Vec<InstanceView> {
        let row = |row: &Row| ParameterView {
            effective: row
                .ports
                .first()
                .and_then(|p| values.get(p))
                .map(|v| v.effective),
            ..row.view.clone()
        };
        self.instances
            .iter()
            .map(|i| InstanceView {
                name: i.name.clone(),
                module: i.module.clone(),
                parameters: i
                    .parameters
                    .iter()
                    .map(|r| {
                        let mut view = row(r);
                        if let Some(drag) = self.drags.get(&(i.name.clone(), r.view.name.clone())) {
                            view.base = drag.value;
                        }
                        view
                    })
                    .collect(),
                inner: i.inner.iter().map(row).collect(),
            })
            .collect()
    }
}

/// An editable parameter, for sending and writing its value.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// The primitive parameters its value is sent to.
    pub ports: Vec<PortAddress>,
    /// Each port's own default (the value without the key in
    /// `project.toml`), in `ports` order: an export's targets can differ.
    pub defaults: Vec<f64>,
    /// Its range.
    pub min: f64,
    /// Its range's upper end.
    pub max: f64,
    /// The module's parameters in declared order.
    pub order: Vec<String>,
    /// ADR 0043: its value set, if it is discrete.
    pub values: Option<Vec<(f64, String)>>,
    /// ADR 0043: how a value between its values is read (and snapped).
    pub snap: Snap,
    /// Whether it is stepped (it has a value set, ADR 0043; [`stepped`]): a
    /// snapshot transition switches it at once.
    pub stepped: bool,
}

impl Target {
    /// `value` as this parameter takes it live: clamped to its range and,
    /// with a value set, snapped as its modules read it (ADR 0043).
    pub fn take(&self, value: f64) -> f64 {
        let clamped = value.max(self.min).min(self.max);
        match &self.values {
            Some(values) => snap_to(values, self.snap, clamped),
            None => clamped,
        }
    }

    /// A value in range that no port has once `written` is in the file
    /// (`None`: the key removed, each port at its own default); `None` when
    /// the range is a single value. The running project takes it for a
    /// parameter whose last send some port refused, so that the M2-2 diff
    /// against the written file sends every port the file's value.
    pub fn unlike(&self, written: Option<f64>) -> Option<f64> {
        let taken: Vec<f64> = match written {
            Some(value) => vec![value],
            None => self.defaults.clone(),
        };
        // A discrete parameter takes one of its values that no port has.
        if let Some(values) = &self.values {
            return values
                .iter()
                .map(|(v, _)| *v)
                .find(|v| !taken.iter().any(|t| t.to_bits() == v.to_bits()));
        }
        let steps = taken.len() + 1;
        (0..=steps)
            .map(|k| self.min + (self.max - self.min) * k as f64 / steps as f64)
            .find(|v| v.is_finite() && !taken.iter().any(|t| t.to_bits() == v.to_bits()))
            .filter(|_| self.min < self.max)
    }
}
