//! The plan the oracle runs, built from the graph.

use std::collections::BTreeMap;

use signal_core::{
    Direction, EventSink, Feedthrough, PortKind, PortShape, PrepareContext, Primitive, Registry,
    RngStream, SinkKind,
};

use super::converters::rate_of;
use super::instances::{Base, EventInput, Fade, Group, Inst, Param, Plan, Step, effective, sum};
use super::{EVENTS_PER_FRAME, OracleError, add_event_source, error, fade_frames, port_address};
use crate::{Graph, Script};

impl Plan {
    /// Instantiates `graph`; after a swap from `old`, an instance with the
    /// same address and type survives with its state (§12). A created
    /// instance is prepared with `generation`: 0 for the first plan, the
    /// version a swap makes for an added one (§12, "Added instances").
    pub(super) fn build(
        registry: &Registry,
        graph: &Graph,
        script: &Script,
        old: Option<Plan>,
        generation: u64,
    ) -> Result<Plan, OracleError> {
        let mut old = old;
        let mut sorted = graph.instances.clone();
        sorted.sort_by(|a, b| a.address.cmp(&b.address));

        let mut plan = Plan {
            instances: Vec::new(),
            order: Vec::new(),
            groups: Vec::new(),
            boundary: Vec::new(),
            state_outputs: Vec::new(),
            outputs: Vec::new(),
            output_ports: Vec::new(),
            output_owner: Vec::new(),
            emitted: Vec::new(),
            event_ports: Vec::new(),
            event_owner: Vec::new(),
            sink: None,
            fade: fade_frames(script.sample_rate),
            incoming: BTreeMap::new(),
        };
        // Old instance index of each survivor.
        let mut survivors: Vec<Option<usize>> = Vec::new();
        for spec in &sorted {
            let Some(module_type) = registry.get(&spec.type_name) else {
                return error(format!("unknown type {}", spec.type_name));
            };
            let descriptor = module_type.descriptor;
            let survivor = old.as_ref().and_then(|old| {
                old.instances.iter().position(|o| {
                    o.address == spec.address
                        && o.type_name == spec.type_name
                        && o.descriptor == descriptor
                })
            });
            let primitive = match (survivor, old.as_mut()) {
                (Some(o), Some(old)) => {
                    // Its primitive moves in; a placeholder stays behind.
                    std::mem::replace(&mut old.instances[o].primitive, (module_type.create)())
                }
                _ => {
                    let mut primitive = (module_type.create)();
                    let context = PrepareContext {
                        sample_rate: f64::from(script.sample_rate),
                        max_frames: 1,
                        rng: RngStream::for_key(script.seed, &spec.address, spec.stream.as_ref()),
                        lent: None,
                        generation,
                    };
                    match &mut primitive {
                        Primitive::Direct(module) => module.prepare(&context),
                        Primitive::StateOutput(module) => module.prepare(&context),
                    }
                    primitive
                }
            };
            let i = plan.instances.len();
            let external = if descriptor.source.is_some() {
                script
                    .inputs
                    .iter()
                    .find(|input| input.instance == spec.address)
                    .map(|input| input.rows.clone())
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let mut inst = Inst {
                external,
                address: spec.address.clone(),
                type_name: spec.type_name.clone(),
                descriptor,
                primitive,
                signal_sources: Vec::new(),
                signal_in: Vec::new(),
                event_inputs: Vec::new(),
                params: Vec::new(),
                outputs: Vec::new(),
                audio: Vec::new(),
                held: Vec::new(),
                event_outputs: Vec::new(),
                sinks: Vec::new(),
                suspended: false,
                fault: None,
                fade: if old.is_some() {
                    Fade::In(0)
                } else {
                    Fade::None
                },
                discards: 0,
                suspension_discards: 0,
                edited_at: None,
                events: Vec::new(),
                ends: Vec::new(),
                divisor: rate_of(&descriptor)?,
                live: Vec::new(),
                row_ports: Vec::new(),
                connected: vec![false; descriptor.ports.len()],
                sources_changed: vec![false; descriptor.ports.len()],
                group: None,
                asleep: false,
            };
            for port in descriptor.ports {
                let address = port_address(&spec.address, port.name)?;
                // A signal is one row, a vector of N is N (§16).
                let rows = match port.shape {
                    PortShape::Signal => 1,
                    PortShape::Vector(n) if n >= 1 => n as usize,
                    _ => 0,
                };
                match (port.direction, port.shape) {
                    (Direction::In, PortShape::Signal | PortShape::Vector(_)) if rows > 0 => {
                        for _ in 0..rows {
                            inst.signal_sources.push(Vec::new());
                            inst.signal_in.push(0.0);
                        }
                    }
                    (Direction::In, PortShape::Events) => inst.event_inputs.push(EventInput {
                        port: address,
                        sources: Vec::new(),
                    }),
                    (Direction::Out, PortShape::Signal | PortShape::Vector(_)) if rows > 0 => {
                        for _ in 0..rows {
                            inst.outputs.push(plan.outputs.len());
                            inst.audio.push(port.kind == PortKind::Audio);
                            inst.held.push(0.0);
                            inst.live.push(0.0);
                            inst.row_ports.push(address.clone());
                            plan.outputs.push(0.0);
                            plan.output_ports.push(address.clone());
                            plan.output_owner.push(i);
                        }
                    }
                    (Direction::Out, PortShape::Events) => {
                        inst.event_outputs.push(plan.emitted.len());
                        inst.sinks.push(EventSink::per_frame(EVENTS_PER_FRAME, 1));
                        plan.emitted.push(Vec::new());
                        plan.event_ports.push(address);
                        plan.event_owner.push(i);
                    }
                    _ => return error(format!("unsupported port {address}")),
                }
            }
            for p in descriptor.parameters {
                let initial = spec
                    .parameters
                    .iter()
                    .find(|(name, _)| name == p.name)
                    .map_or(p.default, |&(_, value)| value);
                inst.params.push(Param {
                    port: port_address(&spec.address, p.name)?,
                    base: Base::new(initial),
                    combine: p.combine,
                    range: p.range,
                    modulation: Vec::new(),
                    events: Vec::new(),
                    held: None,
                    effective: effective(initial, None, p.combine, p.range),
                });
            }
            if let (Some(o), Some(old)) = (survivor, old.as_ref()) {
                let before = &old.instances[o];
                inst.suspended = before.suspended;
                inst.fault = before.fault;
                inst.fade = before.fade;
                inst.discards = before.discards;
                inst.suspension_discards = before.suspension_discards;
                inst.edited_at = before.edited_at;
                // A change it has not seen yet stays to be seen (§12).
                inst.sources_changed = before.sources_changed.clone();
                inst.held = before.held.clone();
                inst.live = before.live.clone();
                for (&new, &was) in inst.outputs.iter().zip(&before.outputs) {
                    plan.outputs[new] = old.outputs[was];
                }
                for (param, was) in inst.params.iter_mut().zip(&before.params) {
                    param.base = was.base;
                    param.effective = was.effective;
                }
            }
            if descriptor.sink == Some(SinkKind::Audio) {
                if plan.sink.is_some() {
                    return error("several audio sinks".to_owned());
                }
                plan.sink = Some(i);
            }
            match descriptor.feedthrough {
                Feedthrough::Direct => {}
                Feedthrough::StateOutput => plan.state_outputs.push(i),
            }
            survivors.push(survivor);
            plan.instances.push(inst);
        }

        plan.connect(graph)?;
        for c in &graph.connections {
            plan.incoming
                .entry(c.to.clone())
                .or_default()
                .push((c.from.clone(), c.scale.to_bits()));
        }
        for list in plan.incoming.values_mut() {
            // Canonical order (§3): by source address, then by scale in
            // `total_cmp` order, as the connections are summed.
            list.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| f64::from_bits(a.1).total_cmp(&f64::from_bits(b.1)))
            });
        }
        if let Some(old) = &old {
            for (inst, survivor) in plan.instances.iter_mut().zip(&survivors) {
                if survivor.is_none() {
                    continue;
                }
                for (i, port) in inst.descriptor.ports.iter().enumerate() {
                    if port.direction != Direction::In {
                        continue;
                    }
                    let address = port_address(&inst.address, port.name)?;
                    if plan.incoming.get(&address) != old.incoming.get(&address) {
                        inst.sources_changed[i] = true;
                    }
                }
            }
        }
        plan.sleep_groups(graph, old.as_ref())?;
        plan.order = plan.direct_order()?;
        if let Some(old) = &old {
            plan.hold_modulation(old, &survivors);
        }
        Ok(plan)
    }

    /// Wires every connection, each input's sources in canonical order:
    /// byte-wise by source port address (ties by scale), §3 and §4.
    fn connect(&mut self, graph: &Graph) -> Result<(), OracleError> {
        let mut connections = graph.connections.clone();
        connections.sort_by(|a, b| {
            (&a.to, &a.from)
                .cmp(&(&b.to, &b.from))
                .then_with(|| a.scale.total_cmp(&b.scale))
        });
        for c in &connections {
            let signal = self.output_ports.iter().position(|p| *p == c.from);
            let event = self.event_ports.iter().position(|p| *p == c.from);
            let Some(inst) = self
                .instances
                .iter_mut()
                .find(|i| i.address == c.to.instance())
            else {
                return error(format!("no instance for {}", c.to));
            };
            let name = c.to.port();
            // The source's rows: all of its port's (a vector's elements).
            let source_rows = signal.map_or(0, |o| {
                self.output_ports[o..]
                    .iter()
                    .take_while(|p| **p == c.from)
                    .count()
            });
            let mut signal_inputs = 0;
            let mut event_inputs = 0;
            let mut found = false;
            for port in inst.descriptor.ports {
                if port.direction != Direction::In {
                    continue;
                }
                let here = port.name == name;
                let rows = match port.shape {
                    PortShape::Signal => 1,
                    PortShape::Vector(n) => n as usize,
                    _ => 0,
                };
                match (port.shape, here, signal, event) {
                    (PortShape::Signal | PortShape::Vector(_), true, Some(o), _)
                        if rows == source_rows =>
                    {
                        // Element by element (§16).
                        for e in 0..rows {
                            inst.signal_sources[signal_inputs + e].push((o + e, c.scale));
                        }
                        found = true;
                    }
                    (PortShape::Events, true, _, Some(e)) => {
                        add_event_source(&mut inst.event_inputs[event_inputs].sources, e);
                        found = true;
                    }
                    _ => {}
                }
                match port.shape {
                    PortShape::Events => event_inputs += 1,
                    _ => signal_inputs += rows,
                }
            }
            if let Some(param) = inst.params.iter_mut().find(|p| p.port == c.to) {
                match (signal, event) {
                    (Some(_), _) if source_rows != 1 => {
                        return error(format!("a vector into a parameter: {} -> {}", c.from, c.to));
                    }
                    (Some(o), _) => param.modulation.push((o, c.scale)),
                    (_, Some(e)) => add_event_source(&mut param.events, e),
                    _ => {}
                }
                found = true;
            }
            if !found || (signal.is_none() && event.is_none()) {
                return error(format!("invalid connection {} -> {}", c.from, c.to));
            }
            if let Some(i) = inst.descriptor.ports.iter().position(|p| p.name == name) {
                inst.connected[i] = true;
            }
        }
        Ok(())
    }

    /// The sleep groups of `graph` (§17): members, driver, boundary
    /// outputs; a group in `old` with the same members, driver and *R*
    /// keeps its state.
    fn sleep_groups(&mut self, graph: &Graph, old: Option<&Plan>) -> Result<(), OracleError> {
        for sleep in &graph.sleep {
            let members: Vec<usize> = (0..self.instances.len())
                .filter(|&i| sleep.contains(&self.instances[i].address))
                .collect();
            let Some(driver) = self.output_ports.iter().position(|p| *p == sleep.driver) else {
                return error(format!(
                    "sleep group driver {} is no signal output",
                    sleep.driver
                ));
            };
            if members.is_empty() || members.contains(&self.output_owner[driver]) || sleep.rest == 0
            {
                return error(format!("invalid sleep group {}", sleep.members));
            }
            let g = self.groups.len();
            for &m in &members {
                if self.instances[m].group.is_some() {
                    return error(format!("overlapping sleep group {}", sleep.members));
                }
                self.instances[m].group = Some(g);
            }
            let mut boundary = Vec::new();
            for inst in &self.instances {
                if inst.group == Some(g) {
                    continue;
                }
                let read = inst
                    .signal_sources
                    .iter()
                    .flatten()
                    .chain(inst.params.iter().flat_map(|p| &p.modulation));
                for &(o, _) in read {
                    if members.contains(&self.output_owner[o]) && !boundary.contains(&o) {
                        boundary.push(o);
                    }
                }
            }
            let key = (sleep.members.clone(), sleep.driver.clone(), sleep.rest);
            let kept = old.and_then(|old| old.groups.iter().find(|g| g.key == key));
            self.groups.push(Group {
                key,
                members,
                driver,
                rest: sleep.rest,
                boundary,
                asleep: kept.is_some_and(|k| k.asleep),
                quiet: kept.map_or(0, |k| k.quiet),
            });
        }
        self.boundary = vec![false; self.outputs.len()];
        for group in &self.groups {
            for &o in &group.boundary {
                self.boundary[o] = true;
            }
        }
        Ok(())
    }

    /// Instance `i`'s sources: the instances whose outputs or events it
    /// reads.
    fn sources_of(&self, i: usize) -> Vec<usize> {
        let inst = &self.instances[i];
        let signals = inst
            .signal_sources
            .iter()
            .flatten()
            .chain(inst.params.iter().flat_map(|p| &p.modulation))
            .map(|&(o, _)| self.output_owner[o]);
        let events = inst
            .event_inputs
            .iter()
            .flat_map(|e| &e.sources)
            .chain(inst.params.iter().flat_map(|p| &p.events))
            .map(|&(e, _)| self.event_owner[e]);
        signals.chain(events).collect()
    }

    /// Phase 3's steps: the direct instances, each after the direct
    /// instances it reads (a state-output source's output is known before
    /// the frame, §2), and each sleep group's decision after its driver and
    /// the direct outside sources of its members, before its direct members
    /// and the direct instances outside that read a member (§17); ties by
    /// address, groups after instances. The order changes nothing (§2), so
    /// any valid one will do.
    fn direct_order(&self) -> Result<Vec<Step>, OracleError> {
        let n = self.instances.len();
        let direct: Vec<bool> = self
            .instances
            .iter()
            .map(|i| i.descriptor.feedthrough == Feedthrough::Direct)
            .collect();
        let sources: Vec<Vec<usize>> = (0..n).map(|i| self.sources_of(i)).collect();
        // before[i]: the direct instances i runs after; after_group[i]: the
        // groups it runs after.
        let mut before: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut after_group: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut group_before: Vec<Vec<usize>> = vec![Vec::new(); self.groups.len()];
        for i in 0..n {
            let group = self.instances[i].group;
            if let Some(g) = group {
                after_group[i].push(g);
            }
            for &s in &sources[i] {
                if direct[s] {
                    before[i].push(s);
                }
                match (group, self.instances[s].group) {
                    // An outside source of a member runs before its group.
                    (Some(g), sg) if sg != Some(g) && direct[s] => group_before[g].push(s),
                    // An outside reader of a member runs after its group.
                    (rg, Some(g)) if rg != Some(g) => after_group[i].push(g),
                    _ => {}
                }
            }
        }
        for (g, group) in self.groups.iter().enumerate() {
            let owner = self.output_owner[group.driver];
            if direct[owner] {
                group_before[g].push(owner);
            }
        }
        let mut done = vec![false; n];
        let mut group_done = vec![false; self.groups.len()];
        let mut order = Vec::new();
        let total = direct.iter().filter(|&&d| d).count() + self.groups.len();
        while order.len() < total {
            let instance = (0..n).find(|&i| {
                direct[i]
                    && !done[i]
                    && before[i].iter().all(|&s| done[s] && s != i)
                    && after_group[i].iter().all(|&g| group_done[g])
            });
            if let Some(i) = instance {
                done[i] = true;
                order.push(Step::Direct(i));
                continue;
            }
            let group = (0..self.groups.len())
                .find(|&g| !group_done[g] && group_before[g].iter().all(|&s| done[s]));
            let Some(g) = group else {
                return error("a cycle without a state-output instance".to_owned());
            };
            group_done[g] = true;
            order.push(Step::Group(g));
        }
        Ok(order)
    }

    /// §12: a surviving parameter left without signal sources holds the sum
    /// of what its removed sources output, or keeps a hold it had; a
    /// parameter that only lost sources still in the plan does not.
    fn hold_modulation(&mut self, old: &Plan, survivors: &[Option<usize>]) {
        let survived: Vec<usize> = survivors.iter().flatten().copied().collect();
        for (inst, survivor) in self.instances.iter_mut().zip(survivors) {
            let Some(o) = *survivor else { continue };
            for (param, was) in inst.params.iter_mut().zip(&old.instances[o].params) {
                if !param.modulation.is_empty() {
                    continue;
                }
                let removed: Vec<(usize, f64)> = was
                    .modulation
                    .iter()
                    .copied()
                    .filter(|&(out, _)| !survived.contains(&old.output_owner[out]))
                    .collect();
                param.held = if !removed.is_empty() {
                    Some(sum(&removed, &old.outputs))
                } else if was.modulation.is_empty() {
                    was.held
                } else {
                    None
                };
            }
        }
    }

    pub(super) fn sink_inputs(&self) -> usize {
        self.sink.map_or(0, |s| self.instances[s].signal_in.len())
    }

    /// The audio sink's inputs this frame, each times its `gain` (§8).
    pub(super) fn recorded(&self) -> Vec<f64> {
        let Some(s) = self.sink else {
            return Vec::new();
        };
        let sink = &self.instances[s];
        let gain = sink
            .params
            .iter()
            .find(|p| p.port.port() == "gain")
            .map(|p| p.effective);
        sink.signal_in
            .iter()
            .map(|&x| gain.map_or(x, |g| g * x))
            .collect()
    }
}
