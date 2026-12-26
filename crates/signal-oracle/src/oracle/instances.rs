//! What the oracle keeps of each instance, parameter and group.

use std::collections::BTreeMap;

use signal_core::{
    Combine, Curve, Direction, Event, EventPayload, EventSink, InstanceAddress, ModuleDescriptor,
    PortAddress, PortShape, Primitive, Range,
};

/// How an instance takes part in a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Running,
    Suspended,
    Muted,
    /// Its sleep group is asleep (§17).
    Asleep,
}

/// One step of phase 3: a direct instance, or a sleep group's decision
/// (§17), after its driver and every outside source of its members and
/// before its members and their outside readers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Direct(usize),
    Group(usize),
}

/// A sleep group of the plan (§17) and its state.
pub(super) struct Group {
    /// Members prefix, driver and *R*: a swap keeps a group's state by them.
    pub(super) key: (InstanceAddress, PortAddress, u64),
    pub(super) members: Vec<usize>,
    /// The driver's output.
    pub(super) driver: usize,
    pub(super) rest: u64,
    /// The members' outputs an instance outside reads.
    pub(super) boundary: Vec<usize>,
    pub(super) asleep: bool,
    /// Quiet frames up to the last one.
    pub(super) quiet: u64,
}

/// The suspension fade of an instance's `audio` outputs (§6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fade {
    None,
    /// Suspended: the next frame is frame `j` of the fade-out.
    Out(u64),
    /// Resumed or added: the next frame it runs is frame `j` of the fade-in.
    In(u64),
}

/// A parameter's base (§5): its value, a running ramp and a ramp held while
/// the instance is suspended.
#[derive(Clone, Copy, Debug)]
pub(super) struct Base {
    pub(super) value: f64,
    /// (from, to, frames, curve, frames run since it started)
    ramp: Option<(f64, f64, u64, Curve, u64)>,
    /// (to, frames, curve)
    pending: Option<(f64, u64, Curve)>,
}

impl Base {
    pub(super) fn new(value: f64) -> Base {
        Base {
            value,
            ramp: None,
            pending: None,
        }
    }

    /// Step 1, on a frame the instance runs: a running ramp moves on; a ramp
    /// held while suspended starts from the value it reaches.
    pub(super) fn advance(&mut self) {
        if let Some((from, to, frames, curve, ran)) = self.ramp {
            let ran = ran + 1;
            if ran >= frames {
                self.value = to;
                self.ramp = None;
            } else {
                self.value = from + (to - from) * curve.eval(ran as f64 / frames as f64);
                self.ramp = Some((from, to, frames, curve, ran));
            }
        }
        if let Some((to, frames, curve)) = self.pending.take() {
            self.ramp = Some((self.value, to, frames, curve, 0));
        }
    }

    /// Step 2: one event; false for a trigger, which a parameter ignores.
    /// While suspended a `set` acts at once and a `ramp` waits (§6).
    pub(super) fn apply(&mut self, payload: EventPayload, suspended: bool) -> bool {
        match payload {
            EventPayload::Set(value)
            | EventPayload::Ramp {
                to: value,
                frames: 0,
                ..
            } => {
                self.value = value;
                self.ramp = None;
                self.pending = None;
            }
            EventPayload::Ramp { to, frames, curve } if suspended => {
                self.pending = Some((to, frames, curve));
            }
            EventPayload::Ramp { to, frames, curve } => {
                self.ramp = Some((self.value, to, frames, curve, 0));
            }
            EventPayload::Trigger => return false,
        }
        true
    }
}

/// The effective value (§5): base and modulation combined, then clamped.
pub(super) fn effective(base: f64, modulation: Option<f64>, combine: Combine, range: Range) -> f64 {
    let value = match (modulation, combine) {
        (None, _) => base,
        (Some(m), Combine::Add) => base + m,
        (Some(m), Combine::Multiply) => base * m,
        (Some(m), Combine::Replace) => m,
    };
    if value < range.min {
        range.min
    } else if value > range.max {
        range.max
    } else {
        value
    }
}

/// The canonical sum of `scale · output`, from +0 (§3).
pub(super) fn sum(sources: &[(usize, f64)], outputs: &[f64]) -> f64 {
    let mut total = 0.0;
    for &(o, scale) in sources {
        total += scale * outputs[o];
    }
    total
}

pub(super) struct Param {
    pub(super) port: PortAddress,
    pub(super) base: Base,
    pub(super) combine: Combine,
    pub(super) range: Range,
    /// Signal sources: (output, scale), canonical order.
    pub(super) modulation: Vec<(usize, f64)>,
    /// Event sources: (event output, connections), canonical order.
    pub(super) events: Vec<(usize, usize)>,
    /// Modulation held from sources a swap removed (§12).
    pub(super) held: Option<f64>,
    /// The effective value in the last frame the instance ran.
    pub(super) effective: f64,
}

pub(super) struct EventInput {
    pub(super) port: PortAddress,
    /// (event output, connections), canonical order.
    pub(super) sources: Vec<(usize, usize)>,
}

pub(super) struct Inst {
    pub(super) address: InstanceAddress,
    pub(super) type_name: String,
    pub(super) descriptor: ModuleDescriptor,
    pub(super) primitive: Primitive,
    /// Per signal input: (output, scale), canonical order.
    pub(super) signal_sources: Vec<Vec<(usize, f64)>>,
    /// This frame's signal input sums.
    pub(super) signal_in: Vec<f64>,
    pub(super) event_inputs: Vec<EventInput>,
    pub(super) params: Vec<Param>,
    /// Its signal outputs (indices into `Plan::outputs`), and which are audio.
    pub(super) outputs: Vec<usize>,
    pub(super) audio: Vec<bool>,
    /// Per signal output: what a suspension or fault fades from.
    pub(super) held: Vec<f64>,
    /// Its event outputs (indices into `Plan::emitted`) and their sinks.
    pub(super) event_outputs: Vec<usize>,
    pub(super) sinks: Vec<EventSink>,
    pub(super) suspended: bool,
    /// Muted, with the frames since (the fault fade's position).
    pub(super) fault: Option<u64>,
    pub(super) fade: Fade,
    pub(super) discards: u64,
    pub(super) suspension_discards: u64,
    pub(super) edited_at: Option<u64>,
    /// This frame's events on its event inputs, and where each input's end.
    pub(super) events: Vec<Event>,
    pub(super) ends: Vec<usize>,
    /// Its rate divisor (§16): it is called on frames that are multiples of
    /// it only.
    pub(super) divisor: u64,
    /// Per signal output row: what it wrote at its last call (0 before),
    /// which its outputs show on the frames between calls (§16).
    pub(super) live: Vec<f64>,
    /// Per signal output row: the output port it belongs to.
    pub(super) row_ports: Vec<PortAddress>,
    /// A source's external rows over the run, from the script (ADR 0038
    /// §7); empty for every other instance.
    pub(super) external: Vec<Vec<f64>>,
    /// Per descriptor port: whether a connection reaches it (ADR 0033).
    pub(super) connected: Vec<bool>,
    /// Per descriptor port: whether a swap since its last call changed its
    /// sources (ADR 0037 §6); handed to its next call, then cleared.
    pub(super) sources_changed: Vec<bool>,
    /// Its sleep group (§17), if any.
    pub(super) group: Option<usize>,
    /// Being gathered while its group is asleep.
    pub(super) asleep: bool,
}

impl Inst {
    /// Whether it is called at frame `n` (§16).
    pub(super) fn ticks_at(&self, n: u64) -> bool {
        n.is_multiple_of(self.divisor)
    }

    pub(super) fn mode(&self) -> Mode {
        if self.fault.is_some() {
            Mode::Muted
        } else if self.suspended {
            Mode::Suspended
        } else if self.asleep {
            Mode::Asleep
        } else {
            Mode::Running
        }
    }

    /// The first output port: signal (or vector), then event; none without
    /// outputs.
    pub(super) fn first_port(&self) -> Option<PortAddress> {
        let event = self.ports(Direction::Out, PortShape::Events);
        self.row_ports.iter().cloned().chain(event).next()
    }

    pub(super) fn ports(&self, direction: Direction, shape: PortShape) -> Vec<PortAddress> {
        self.descriptor
            .ports
            .iter()
            .filter(|p| p.direction == direction && p.shape == shape)
            .filter_map(|p| PortAddress::new(&self.address, p.name).ok())
            .collect()
    }
}

/// An instantiated graph and the values of its last frame.
pub(super) struct Plan {
    /// In address order.
    pub(super) instances: Vec<Inst>,
    /// Phase 3's steps: direct instances in an order that runs each source
    /// first, and the sleep groups' decisions.
    pub(super) order: Vec<Step>,
    pub(super) groups: Vec<Group>,
    /// Per output: a sleep group's boundary output (§17).
    pub(super) boundary: Vec<bool>,
    /// State-output instances.
    pub(super) state_outputs: Vec<usize>,
    /// Every signal output's value as readers see it: of this frame once its
    /// owner has run, of the last frame before.
    pub(super) outputs: Vec<f64>,
    pub(super) output_ports: Vec<PortAddress>,
    pub(super) output_owner: Vec<usize>,
    /// Every event output's events of this frame, in emission order, its
    /// address and its instance.
    pub(super) emitted: Vec<Vec<EventPayload>>,
    pub(super) event_ports: Vec<PortAddress>,
    pub(super) event_owner: Vec<usize>,
    pub(super) sink: Option<usize>,
    pub(super) fade: u64,
    /// Each target's sources as (source port, scale bits), sorted: what the
    /// next swap compares a survivor's inputs with (ADR 0037 §6).
    pub(super) incoming: BTreeMap<PortAddress, Vec<(PortAddress, u64)>>,
}
