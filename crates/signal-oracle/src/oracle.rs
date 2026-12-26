//! The interpreter. Section numbers are those of `docs/semantics.md`.

use std::collections::BTreeMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};

use signal_core::{
    Direction, Event, EventPayload, Feedthrough, Inputs, InstanceAddress, Outputs, PortAddress,
    PortShape, Primitive, Registry,
};

use crate::{
    DiscardReason, ExternalEvent, FaultReason, Graph, InstanceEnd, Output, ParameterEnd, Record,
    Script, Source,
};

mod build;
mod converters;
mod instances;

pub(crate) use converters::with_converters;
use instances::{Fade, Mode, Plan, Step, effective, sum};

/// Events an event output keeps per frame (§4).
const EVENTS_PER_FRAME: usize = 16;

/// The fault fade (§7).
const FAULT_FADE: u64 = 64;

/// The largest output magnitude (§7).
const MAGNITUDE: f64 = 1e6;

/// Why the oracle could not run a graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OracleError(pub String);

impl fmt::Display for OracleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "oracle: {}", self.0)
    }
}

impl std::error::Error for OracleError {}

fn error<T>(message: String) -> Result<T, OracleError> {
    Err(OracleError(message))
}

/// Runs `graph` for `script.frames` frames, one at a time.
pub fn run(registry: &Registry, graph: &Graph, script: &Script) -> Result<Output, OracleError> {
    let fade = fade_frames(script.sample_rate);
    let mut plan = Plan::build(
        registry,
        &with_converters(registry, graph)?,
        script,
        None,
        0,
    )?;
    let mut output = Output {
        channels: plan.sink_inputs(),
        ..Output::default()
    };
    let mut version = 0;
    for n in 0..script.frames {
        let mut records = Vec::new();
        // Phase 1 (§2): a swap, then edits, then external events.
        if let Some(swap) = script.swaps.iter().find(|s| s.frame == n) {
            let graph = with_converters(registry, &swap.graph)?;
            version += 1;
            plan = Plan::build(registry, &graph, script, Some(plan), version)?;
            records.push(Record::Swap {
                frame: n,
                version,
                plan_version: swap.graph.version,
            });
            if plan.sink_inputs() != output.channels {
                return error("a swap changed the audio sink".to_owned());
            }
        }
        for edit in script.edits.iter().filter(|e| e.frame == n) {
            plan.edit(&edit.instance, edit.resume, n, &mut records);
        }
        let mut externals: Vec<&ExternalEvent> =
            script.events.iter().filter(|e| e.frame == n).collect();
        externals.sort_by_key(|e| e.sequence);
        plan.frame(n, &externals, fade, &mut records);
        output.samples.extend(plan.recorded());
        // §9: a swap, edits by instance, events and discards by target (in
        // delivery order), faults by instance.
        records.sort_by(|a, b| order(a).cmp(&order(b)));
        output.log.extend(records);
    }
    output.instances = plan.instance_ends();
    output.parameters = plan.parameter_ends();
    Ok(output)
}

/// A record's place in its frame's log (§9).
fn order(record: &Record) -> (u8, &str) {
    match record {
        Record::Swap { .. } => (0, ""),
        Record::Suspend { address, .. } | Record::Resume { address, .. } => (1, address.as_str()),
        Record::Event { target, .. } | Record::Discard { target, .. } => (2, target.as_str()),
        Record::Fault { address, .. } => (3, address.as_str()),
    }
}

/// The suspension fade length *F* (§6).
fn fade_frames(sample_rate: u32) -> u64 {
    ((u64::from(sample_rate) * 5 + 500) / 1000).max(1)
}

/// Frame `j` of a fade-out of `len` frames from `held` (§6, §7).
fn fade_out(held: f64, j: u64, len: u64) -> f64 {
    if j + 1 >= len {
        0.0
    } else {
        held * ((len - 1 - j) as f64 / len as f64)
    }
}

/// Frame `j` of a fade-in of `len` frames to `live` (§6).
fn fade_in(live: f64, j: u64, len: u64) -> f64 {
    if j + 1 >= len {
        live
    } else {
        live * ((j + 1) as f64 / len as f64)
    }
}

/// What the fault guard finds wrong with a value (§7).
fn fault_of(value: f64) -> Option<FaultReason> {
    if !value.is_finite() {
        Some(FaultReason::NonFinite)
    } else if value.abs() > MAGNITUDE {
        Some(FaultReason::Magnitude)
    } else {
        None
    }
}

impl Plan {
    /// A suspend or resume (§6), unless it does not fit the instance's state
    /// or the instance had one this frame already.
    fn edit(&mut self, address: &InstanceAddress, resume: bool, n: u64, records: &mut Vec<Record>) {
        let Some(inst) = self.instances.iter_mut().find(|i| i.address == *address) else {
            return;
        };
        if inst.suspended != resume || inst.edited_at == Some(n) {
            return;
        }
        inst.edited_at = Some(n);
        if resume {
            inst.suspended = false;
            if inst.fault.is_none() {
                inst.fade = Fade::In(0);
            }
            records.push(Record::Resume {
                frame: n,
                address: address.clone(),
                discarded: inst.suspension_discards,
            });
        } else {
            inst.suspended = true;
            inst.suspension_discards = 0;
            if inst.fault.is_none() {
                for (held, &o) in inst.held.iter_mut().zip(&inst.outputs) {
                    *held = self.outputs[o];
                }
                inst.fade = Fade::Out(0);
            }
            records.push(Record::Suspend {
                frame: n,
                address: address.clone(),
            });
        }
    }

    /// Phases 2–4 of frame `n` (§2), with the sleep groups' rule (§17).
    fn frame(
        &mut self,
        n: u64,
        externals: &[&ExternalEvent],
        fade: u64,
        records: &mut Vec<Record>,
    ) {
        self.fade = fade;
        for events in &mut self.emitted {
            events.clear();
        }
        // §17: an awake group falls asleep at a multiple of R after R quiet
        // frames.
        for group in &mut self.groups {
            if !group.asleep && n.is_multiple_of(group.rest) && group.quiet >= group.rest {
                group.asleep = true;
            }
        }
        let asleep = |plan: &Plan, i: usize| {
            plan.instances[i]
                .group
                .is_some_and(|g| plan.groups[g].asleep)
        };
        // An asleep group's state-output members emit at its decision, if
        // it wakes.
        for k in 0..self.state_outputs.len() {
            let i = self.state_outputs[k];
            if !asleep(self, i) {
                self.emit(i, n, records);
            }
        }
        for k in 0..self.order.len() {
            match self.order[k] {
                Step::Direct(i) if asleep(self, i) => {}
                Step::Direct(i) => self.process(i, n, externals, records),
                Step::Group(g) if self.groups[g].asleep => {
                    if self.wakes(g, n, externals) {
                        self.groups[g].asleep = false;
                        self.groups[g].quiet = 0;
                        for m in self.groups[g].members.clone() {
                            if self.instances[m].descriptor.feedthrough == Feedthrough::StateOutput
                            {
                                self.emit(m, n, records);
                            }
                        }
                    } else {
                        for m in self.groups[g].members.clone() {
                            self.sleep(m, n, externals, records);
                        }
                    }
                }
                Step::Group(_) => {}
            }
        }
        for k in 0..self.state_outputs.len() {
            let i = self.state_outputs[k];
            if !asleep(self, i) {
                self.absorb(i, n, externals, records);
            }
        }
        for g in 0..self.groups.len() {
            if !self.groups[g].asleep {
                let loud = self.loud(g, externals, true);
                let group = &mut self.groups[g];
                group.quiet = if loud {
                    0
                } else {
                    group.quiet.saturating_add(1)
                };
            }
        }
    }

    /// Whether asleep group `g` wakes at this frame: its driver is 0.5 or
    /// more, or an event reaches a member's event input (§17).
    fn wakes(&self, g: usize, _n: u64, externals: &[&ExternalEvent]) -> bool {
        self.loud(g, externals, false)
    }

    /// Whether group `g`'s frame is not quiet: its driver at 0.5 or more,
    /// an event reaching a member's event input, or (with `boundary`, once
    /// the frame has run) a boundary output not exactly zero (§17).
    fn loud(&self, g: usize, externals: &[&ExternalEvent], boundary: bool) -> bool {
        let group = &self.groups[g];
        if self.outputs[group.driver] >= 0.5 {
            return true;
        }
        if boundary && group.boundary.iter().any(|&o| self.outputs[o] != 0.0) {
            return true;
        }
        group.members.iter().any(|&m| {
            self.instances[m].event_inputs.iter().any(|input| {
                externals.iter().any(|e| e.target == input.port)
                    || input
                        .sources
                        .iter()
                        .any(|&(e, _)| !self.emitted[e].is_empty())
            })
        })
    }

    /// Member `i`'s frame `n` while its group is asleep (§17): not called;
    /// its parameters keep time; its boundary outputs read exactly +0.0 and
    /// the others hold; suspended or muted, it fades as it would awake.
    fn sleep(&mut self, i: usize, n: u64, externals: &[&ExternalEvent], records: &mut Vec<Record>) {
        self.instances[i].asleep = true;
        let mode = self.gather(i, n, externals, records);
        self.instances[i].asleep = false;
        match mode {
            Mode::Asleep | Mode::Running => {
                for &o in &self.instances[i].outputs {
                    if self.boundary[o] {
                        self.outputs[o] = 0.0;
                    }
                }
            }
            Mode::Suspended => self.fade_suspended(i),
            Mode::Muted => self.fade_muted(i),
        }
    }

    /// Instance `i`'s inputs for frame `n` (§3, §4, §5; §6 when suspended).
    fn gather(
        &mut self,
        i: usize,
        n: u64,
        externals: &[&ExternalEvent],
        records: &mut Vec<Record>,
    ) -> Mode {
        let inst = &mut self.instances[i];
        let mode = inst.mode();
        for (p, sources) in inst.signal_sources.iter().enumerate() {
            inst.signal_in[p] = sum(sources, &self.outputs);
        }

        let mut discards = 0;
        inst.events.clear();
        inst.ends.clear();
        for input in &inst.event_inputs {
            let mut arrivals: Vec<(EventPayload, Source)> = externals
                .iter()
                .filter(|e| e.target == input.port)
                .map(|e| (e.payload, Source::External(e.sequence)))
                .collect();
            for &(e, copies) in &input.sources {
                for &payload in &self.emitted[e] {
                    for _ in 0..copies {
                        arrivals.push((payload, Source::Port(self.event_ports[e].clone())));
                    }
                }
            }
            for (payload, source) in arrivals {
                let (frame, target) = (n, input.port.clone());
                records.push(match mode {
                    Mode::Running => {
                        inst.events.push(Event { offset: 0, payload });
                        Record::Event {
                            frame,
                            target,
                            payload,
                            source,
                        }
                    }
                    Mode::Suspended | Mode::Muted | Mode::Asleep => {
                        discards += 1;
                        Record::Discard {
                            frame,
                            target,
                            payload,
                            source,
                            reason: if mode == Mode::Muted {
                                DiscardReason::Muted
                            } else {
                                DiscardReason::Suspended
                            },
                        }
                    }
                });
            }
            inst.ends.push(inst.events.len());
        }

        for param in &mut inst.params {
            // Asleep, parameters keep time (§17).
            if matches!(mode, Mode::Running | Mode::Asleep) {
                param.base.advance();
            }
            let mut arrivals: Vec<(EventPayload, Source)> = externals
                .iter()
                .filter(|e| e.target == param.port)
                .map(|e| (e.payload, Source::External(e.sequence)))
                .collect();
            for &(e, copies) in &param.events {
                for &payload in &self.emitted[e] {
                    for _ in 0..copies {
                        arrivals.push((payload, Source::Port(self.event_ports[e].clone())));
                    }
                }
            }
            for (payload, source) in arrivals {
                let applied = match mode {
                    Mode::Muted => None,
                    _ => Some(param.base.apply(payload, mode == Mode::Suspended)),
                };
                let is_set = matches!(
                    payload,
                    EventPayload::Set(_) | EventPayload::Ramp { frames: 0, .. }
                );
                if applied == Some(true) && is_set {
                    param.held = None;
                }
                let reason = match (applied, mode) {
                    (Some(true), _) => None,
                    (None, _) => Some(DiscardReason::Muted),
                    (Some(false), Mode::Suspended) => Some(DiscardReason::Suspended),
                    (Some(false), _) => Some(DiscardReason::NotAParameterEvent),
                };
                let (frame, target) = (n, param.port.clone());
                records.push(match reason {
                    None => Record::Event {
                        frame,
                        target,
                        payload,
                        source,
                    },
                    Some(reason) => {
                        discards += 1;
                        Record::Discard {
                            frame,
                            target,
                            payload,
                            source,
                            reason,
                        }
                    }
                });
            }
            if mode == Mode::Running {
                let modulation = if param.modulation.is_empty() {
                    param.held
                } else {
                    Some(sum(&param.modulation, &self.outputs))
                };
                param.effective =
                    effective(param.base.value, modulation, param.combine, param.range);
            }
        }

        inst.discards += discards;
        if mode == Mode::Suspended {
            inst.suspension_discards += discards;
        }
        mode
    }

    /// A direct instance's frame `n` (phase 3).
    fn process(
        &mut self,
        i: usize,
        n: u64,
        externals: &[&ExternalEvent],
        records: &mut Vec<Record>,
    ) {
        match self.gather(i, n, externals, records) {
            // Between its ticks it shows what it wrote last (§16).
            Mode::Running if !self.instances[i].ticks_at(n) => {
                let live = self.instances[i].live.clone();
                self.commit(i, n, true, &live, records);
            }
            Mode::Running => {
                let inst = &mut self.instances[i];
                let mut outputs = vec![0.0; inst.outputs.len()];
                for sink in &mut inst.sinks {
                    sink.start_call(1);
                }
                let params: Vec<f64> = inst.params.iter().map(|p| p.effective).collect();
                // A source's external rows at this frame (one per output
                // row), 0 where the script gives none.
                let external: Vec<f64> = if inst.descriptor.source.is_some() {
                    let at = usize::try_from(n).unwrap_or(usize::MAX);
                    (0..inst.outputs.len())
                        .map(|r| {
                            inst.external
                                .get(r)
                                .and_then(|row| row.get(at))
                                .copied()
                                .unwrap_or(0.0)
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let inputs = Inputs::new(1, &inst.signal_in, &params, &inst.events, &inst.ends)
                    .with_connected(&inst.connected)
                    .with_sources_changed(&inst.sources_changed)
                    .with_external(&external);
                let mut out = Outputs::new(1, &mut outputs, &mut inst.sinks);
                let ok = match &mut inst.primitive {
                    Primitive::Direct(module) => {
                        catch_unwind(AssertUnwindSafe(|| module.process(&inputs, &mut out))).is_ok()
                    }
                    Primitive::StateOutput(_) => true,
                };
                inst.sources_changed.fill(false);
                self.commit(i, n, ok, &outputs, records);
            }
            Mode::Suspended | Mode::Asleep => self.fade_suspended(i),
            Mode::Muted => self.fade_muted(i),
        }
    }

    /// A state-output instance's emit at frame `n` (phase 2).
    fn emit(&mut self, i: usize, n: u64, records: &mut Vec<Record>) {
        match self.instances[i].mode() {
            Mode::Running if !self.instances[i].ticks_at(n) => {
                let live = self.instances[i].live.clone();
                self.commit(i, n, true, &live, records);
            }
            Mode::Running => {
                let inst = &mut self.instances[i];
                let mut outputs = vec![0.0; inst.outputs.len()];
                for sink in &mut inst.sinks {
                    sink.start_call(1);
                }
                let mut out = Outputs::new(1, &mut outputs, &mut inst.sinks);
                let ok = match &mut inst.primitive {
                    Primitive::StateOutput(module) => {
                        catch_unwind(AssertUnwindSafe(|| module.emit(&mut out))).is_ok()
                    }
                    Primitive::Direct(_) => true,
                };
                self.commit(i, n, ok, &outputs, records);
            }
            Mode::Suspended | Mode::Asleep => self.fade_suspended(i),
            Mode::Muted => self.fade_muted(i),
        }
    }

    /// A state-output instance's absorb at frame `n` (phase 4). A panic
    /// here mutes it from the next frame; this frame's outputs stand (§14).
    fn absorb(
        &mut self,
        i: usize,
        n: u64,
        externals: &[&ExternalEvent],
        records: &mut Vec<Record>,
    ) {
        if self.gather(i, n, externals, records) != Mode::Running || !self.instances[i].ticks_at(n)
        {
            return;
        }
        let inst = &mut self.instances[i];
        let params: Vec<f64> = inst.params.iter().map(|p| p.effective).collect();
        let inputs = Inputs::new(1, &inst.signal_in, &params, &inst.events, &inst.ends)
            .with_connected(&inst.connected)
            .with_sources_changed(&inst.sources_changed);
        let ok = match &mut inst.primitive {
            Primitive::StateOutput(module) => {
                catch_unwind(AssertUnwindSafe(|| module.absorb(&inputs))).is_ok()
            }
            Primitive::Direct(_) => true,
        };
        inst.sources_changed.fill(false);
        if !ok {
            for (held, &o) in inst.held.iter_mut().zip(&inst.outputs) {
                *held = self.outputs[o];
            }
            inst.fault = Some(0);
            records.push(Record::Fault {
                frame: n,
                address: inst.address.clone(),
                port: inst.first_port(),
                reason: FaultReason::Panic,
            });
        }
    }

    /// After a call of instance `i` at frame `n` that wrote `live` (`ok`:
    /// it did not panic): the fault guard (§7), then the outputs become
    /// visible, `audio` ones through a fade-in, and its events are kept.
    fn commit(&mut self, i: usize, n: u64, ok: bool, live: &[f64], records: &mut Vec<Record>) {
        let fault = if ok {
            self.check(i, live)
        } else {
            Some((self.instances[i].first_port(), FaultReason::Panic))
        };
        let inst = &mut self.instances[i];
        if let Some((port, reason)) = fault {
            // Muted from this frame, fading from what readers saw before it.
            for (held, &o) in inst.held.iter_mut().zip(&inst.outputs) {
                *held = self.outputs[o];
            }
            inst.fault = Some(0);
            records.push(Record::Fault {
                frame: n,
                address: inst.address.clone(),
                port,
                reason,
            });
            self.fade_muted(i);
            return;
        }
        for (p, &o) in inst.outputs.iter().enumerate() {
            self.outputs[o] = match inst.fade {
                Fade::In(j) if inst.audio[p] => fade_in(live[p], j, self.fade),
                _ => live[p],
            };
        }
        if let Fade::In(j) = inst.fade {
            inst.fade = if j + 1 >= self.fade {
                Fade::None
            } else {
                Fade::In(j + 1)
            };
        }
        inst.live.copy_from_slice(live);
        for (sink, &e) in inst.sinks.iter().zip(&inst.event_outputs) {
            self.emitted[e] = sink.events().iter().map(|event| event.payload).collect();
        }
    }

    /// The fault guard's check of one frame's outputs: signal outputs, then
    /// event outputs, in descriptor order (§7).
    fn check(&self, i: usize, live: &[f64]) -> Option<(Option<PortAddress>, FaultReason)> {
        let inst = &self.instances[i];
        for (p, &value) in live.iter().enumerate() {
            if let Some(reason) = fault_of(value) {
                return Some((inst.row_ports.get(p).cloned(), reason));
            }
        }
        let events = inst.ports(Direction::Out, PortShape::Events);
        for (k, sink) in inst.sinks.iter().enumerate() {
            let port = events.get(k).cloned();
            if sink.first_overflow().is_some() {
                return Some((port, FaultReason::EventOverflow));
            }
            for event in sink.events() {
                let value = match event.payload {
                    EventPayload::Set(value) | EventPayload::Ramp { to: value, .. } => value,
                    EventPayload::Trigger => continue,
                };
                if let Some(reason) = fault_of(value) {
                    return Some((port, reason));
                }
            }
        }
        None
    }

    /// A suspended instance's outputs: `audio` ones fade out, the others hold
    /// (§6).
    fn fade_suspended(&mut self, i: usize) {
        let inst = &mut self.instances[i];
        if let Fade::Out(j) = inst.fade {
            for (p, &o) in inst.outputs.iter().enumerate() {
                if inst.audio[p] {
                    self.outputs[o] = fade_out(inst.held[p], j, self.fade);
                }
            }
            inst.fade = Fade::Out(j + 1);
        }
    }

    /// A muted instance's outputs: the 64-frame fault fade (§7).
    fn fade_muted(&mut self, i: usize) {
        let inst = &mut self.instances[i];
        if let Some(j) = inst.fault {
            for (p, &o) in inst.outputs.iter().enumerate() {
                self.outputs[o] = fade_out(inst.held[p], j, FAULT_FADE);
            }
            inst.fault = Some(j + 1);
        }
    }

    fn instance_ends(&self) -> Vec<InstanceEnd> {
        self.instances
            .iter()
            .map(|i| InstanceEnd {
                address: i.address.clone(),
                suspended: i.suspended,
                muted: i.fault.is_some(),
                discards: i.discards,
            })
            .collect()
    }

    fn parameter_ends(&self) -> Vec<ParameterEnd> {
        let mut ends: BTreeMap<PortAddress, ParameterEnd> = BTreeMap::new();
        for param in self.instances.iter().flat_map(|i| &i.params) {
            ends.insert(
                param.port.clone(),
                ParameterEnd {
                    port: param.port.clone(),
                    base: param.base.value,
                    effective: param.effective,
                },
            );
        }
        ends.into_values().collect()
    }
}

/// An event source of an input: duplicate connections from one output
/// deliver each of its events once per connection, in a row.
fn add_event_source(sources: &mut Vec<(usize, usize)>, e: usize) {
    match sources.iter_mut().find(|(s, _)| *s == e) {
        Some((_, copies)) => *copies += 1,
        None => sources.push((e, 1)),
    }
}

fn port_address(instance: &InstanceAddress, name: &str) -> Result<PortAddress, OracleError> {
    PortAddress::new(instance, name).map_err(|e| OracleError(format!("{instance}.{name}: {e}")))
}
