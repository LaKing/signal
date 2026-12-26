//! One plan's state: its slots, lanes, parameters and boundaries, sized when
//! the plan is prepared, and what a plan swap moves from the old to the new.

use super::*;

/// Everything that belongs to one instantiated plan: instances, ports, buffers
/// and the frame log, whose records name this plan's ports and instances.
///
/// The real-time [`Controller`](crate::Controller) keeps one without
/// primitives as a structural mirror of the running plan: what a swap is
/// prepared against and what log records are read with.
#[derive(Debug)]
pub(crate) struct PlanState {
    pub(super) instances: Vec<InstanceAddress>,
    pub(super) instance_ids: BTreeMap<InstanceAddress, usize>,
    /// Each instance's type and descriptor: what decides whether it survives a swap.
    pub(super) types: Vec<(&'static str, ModuleDescriptor)>,
    /// Every port, in address order: a [`PortId`] indexes it.
    pub(super) ports: Vec<PortAddress>,
    pub(super) roles: Vec<Option<(usize, Role)>>,
    /// The strongly connected components, in execution order (ADR 0019 §1).
    pub(super) units: Units,
    /// The units grouped into tasks for the workers (ADR 0019 §2).
    pub(super) tasks: Tasks,
    /// The sleep groups (ADR 0044 §11) and their states, by group.
    pub(super) groups: Vec<Group>,
    pub(super) group_states: Vec<GroupState>,
    /// For a swap's new plan: its groups in the old plan as well, (new,
    /// old), whose state moves at the commit.
    pub(super) kept_groups: Vec<(usize, usize)>,
    /// Per signal output row: a sleep group's boundary output, which reads
    /// exactly +0.0 while the group is asleep (the others hold).
    pub(super) boundary: Vec<bool>,
    pub(super) last_edit: Vec<Option<(EditKind, Frame)>>,

    /// The block capacity *K*: the stride of every per-frame buffer.
    pub(super) capacity: usize,
    /// Summed signal inputs of the last frame.
    pub(super) signal_in: Vec<f64>,
    /// The sources' external rows for the next block (ADR 0038 §7), row
    /// major, `capacity` frames each: what the driver writes before a
    /// block ([`Engine::source_rows_mut`]).
    pub(super) external: Vec<f64>,
    pub(super) signal_sources: Vec<Vec<(usize, f64)>>,
    /// What readers saw of every signal output in the last frame.
    pub(super) outputs: Vec<f64>,
    pub(super) output_audio: Vec<bool>,
    pub(super) output_ports: Vec<PortId>,
    pub(super) sink_ports: Vec<PortId>,
    pub(super) event_inputs: Vec<EventInput>,
    /// Effective values of the last frame.
    pub(super) param_values: Vec<f64>,
    /// Each input port's and parameter's sources as (source port, scale
    /// bits), in canonical order: what the next swap compares a survivor's
    /// inputs with (ADR 0037 §6, `Inputs::sources_changed`).
    pub(super) incoming: BTreeMap<PortAddress, Vec<(PortAddress, u64)>>,
    /// Every per-instance buffer the units write: slots, primitives,
    /// parameters, the block's outputs, inputs and events (ADR 0020).
    pub(super) cells: PlanCells,
    /// The block's log and the counters of what did not fit.
    pub(super) out: Out,
    /// Scratch for [`Engine::drain_log`]'s canonical order, as large as the log.
    pub(super) log_order: Vec<usize>,
}

impl PlanState {
    /// Instantiates `plan`. With `old` (a swap), an instance of `old` with the
    /// same address, type and descriptor survives: it is not created, and is
    /// returned as a (new, old) pair; every other instance fades in. A
    /// created instance is prepared with `generation` (`PrepareContext`).
    pub(super) fn build(
        plan: &ExecutionPlan,
        registry: &Registry,
        config: EngineConfig,
        upfront: &[ExternalEvent],
        old: Option<&PlanState>,
        generation: u64,
    ) -> Result<(PlanState, Vec<(usize, usize)>), EngineError> {
        // Before anything is created or allocated for the plan: its vectors
        // and its footprint within their limits (`docs/semantics.md` §16).
        for instance in &plan.instances {
            for p in instance.descriptor.ports {
                if let PortShape::Vector(width) = p.shape
                    && width > MAX_VECTOR_WIDTH
                {
                    return Err(EngineError::VectorTooWide {
                        port: port_address(&instance.address, p.name)?,
                        width,
                    });
                }
            }
        }
        let capacity = config.block_capacity.max(1);
        let (values, all) = footprint(plan, capacity, config.threads.clamp(1, MAX_THREADS));
        for (what, bytes, budget) in [
            ("value buffers", values, MAX_PREPARED_BYTES),
            ("buffers in all", all, MAX_RESERVED_BYTES),
        ] {
            if bytes.is_none_or(|b| b > budget) {
                return Err(EngineError::PlanTooLarge {
                    what,
                    bytes,
                    capacity,
                    budget,
                });
            }
        }

        // Every port of every instance, in address order.
        let mut all_ports = BTreeSet::new();
        for instance in &plan.instances {
            let descriptor = instance.descriptor;
            let names = descriptor.ports.iter().map(|p| p.name);
            for name in names.chain(descriptor.parameters.iter().map(|p| p.name)) {
                all_ports.insert(port_address(&instance.address, name)?);
            }
        }
        let ports: Vec<PortAddress> = all_ports.into_iter().collect();
        let mut roles: Vec<Option<(usize, Role)>> = vec![None; ports.len()];
        // Each port's rows: 1 for a signal or parameter, N for a vector.
        let mut port_rows = vec![0usize; ports.len()];
        // M2.7-2: what the host lends each instance, asked once per plan
        // state with every instance in address order; never read here.
        let mut lent = match registry.host() {
            Some(host) => {
                let all: Vec<_> = plan
                    .instances
                    .iter()
                    .map(|i| (&i.address, i.type_name))
                    .collect();
                host.lend(&all)
            }
            None => Vec::new(),
        };
        lent.resize(plan.instances.len(), None);

        let mut instances = Vec::with_capacity(plan.instances.len());
        let mut instance_ids = BTreeMap::new();
        let mut types = Vec::with_capacity(plan.instances.len());
        let mut slots = Vec::with_capacity(plan.instances.len());
        let mut primitives = Vec::with_capacity(plan.instances.len());
        let mut survivors = Vec::new();
        let mut signal_inputs = 0;
        // The sources' external rows (ADR 0038 §7), in instance order.
        let mut external_rows = 0usize;
        let mut event_inputs = Vec::new();
        let mut output_audio = Vec::new();
        let mut output_ports = Vec::new();
        let mut sinks = Vec::new();
        let mut sink_ports = Vec::new();
        let mut params = Vec::new();
        let mut param_values = Vec::new();

        for (index, instance) in plan.instances.iter().enumerate() {
            let address = &instance.address;
            let descriptor = instance.descriptor;
            if instance_ids.insert(address.clone(), index).is_some() {
                return Err(EngineError::InvalidSchedule);
            }
            let module_type =
                registry
                    .get(instance.type_name)
                    .ok_or_else(|| EngineError::UnknownModuleType {
                        instance: address.clone(),
                        type_name: instance.type_name,
                    })?;
            if module_type.descriptor != descriptor {
                return Err(EngineError::DescriptorMismatch {
                    instance: address.clone(),
                });
            }
            // M2.8-6: one rate per type (`docs/semantics.md` §16); a divided
            // rate has no event ports, no declared latency and no sink.
            let divisor = u64::from(
                descriptor
                    .rate()
                    .ok_or_else(|| EngineError::MixedRates {
                        instance: address.clone(),
                    })?
                    .get(),
            );
            if divisor > 1 {
                let limit = if descriptor
                    .ports
                    .iter()
                    .any(|p| p.shape == PortShape::Events)
                {
                    Some("event ports")
                } else if descriptor.latency.is_some() {
                    Some("a declared latency")
                } else if descriptor.sink.is_some() {
                    Some("a sink")
                } else if descriptor.source.is_some() {
                    // ADR 0038 §7: a source's rows are per frame.
                    Some("a source")
                } else {
                    None
                };
                if let Some(what) = limit {
                    return Err(EngineError::UnsupportedRate {
                        instance: address.clone(),
                        what,
                    });
                }
            }
            let kind = (instance.type_name, descriptor);
            let survivor = old.and_then(|old| {
                let &o = old.instance_ids.get(address)?;
                (old.types.get(o) == Some(&kind)).then_some(o)
            });
            let primitive = match survivor {
                // Its primitive moves in at commit; the old one passed the
                // feedthrough check with this same descriptor.
                Some(o) => {
                    survivors.push((index, o));
                    None
                }
                None => {
                    let mut primitive = (module_type.create)();
                    if primitive.feedthrough() != descriptor.feedthrough {
                        return Err(EngineError::FeedthroughMismatch {
                            instance: address.clone(),
                        });
                    }
                    let context = PrepareContext {
                        sample_rate: f64::from(config.sample_rate),
                        max_frames: config.block_capacity,
                        rng: RngStream::for_key(config.seed, address, instance.stream.as_ref()),
                        lent: lent.get_mut(index).and_then(Option::take),
                        generation,
                    };
                    match &mut primitive {
                        Primitive::Direct(module) => module.prepare(&context),
                        Primitive::StateOutput(module) => module.prepare(&context),
                    }
                    // M2.7-8: every delivered result of a latent module is
                    // hashed, so a latent module must expose its result.
                    if let Primitive::StateOutput(module) = &primitive
                        && descriptor.latency.is_some()
                        && module.result_words() == 0
                    {
                        return Err(EngineError::LatentWithoutResult {
                            instance: address.clone(),
                        });
                    }
                    Some(primitive)
                }
            };

            let starts = (
                signal_inputs,
                event_inputs.len(),
                output_audio.len(),
                sinks.len(),
                params.len(),
            );
            for p in descriptor.ports {
                let port = port_address(address, p.name)?;
                let id = ports.binary_search(&port).unwrap_or(usize::MAX);
                // A vector of N is N rows, from its first (M2.8-6).
                let rows = p.shape.rows();
                if let Some(r) = port_rows.get_mut(id) {
                    *r = rows;
                }
                let role = match (p.direction, p.shape) {
                    (_, PortShape::Vector(0)) => {
                        return Err(EngineError::UnsupportedShape { port });
                    }
                    (Direction::In, PortShape::Signal | PortShape::Vector(_)) => {
                        signal_inputs += rows;
                        Role::SignalIn(signal_inputs - rows)
                    }
                    (Direction::In, PortShape::Events) => {
                        event_inputs.push(EventInput {
                            port: PortId(id),
                            sources: Vec::new(),
                        });
                        Role::EventIn(event_inputs.len() - 1)
                    }
                    (Direction::Out, PortShape::Signal | PortShape::Vector(_)) => {
                        for _ in 0..rows {
                            output_audio.push(p.kind == PortKind::Audio);
                            output_ports.push(PortId(id));
                        }
                        Role::SignalOut(output_audio.len() - rows)
                    }
                    (Direction::Out, PortShape::Events) => {
                        sinks.push(EventSink::per_frame(
                            EVENTS_PER_FRAME,
                            config.block_capacity,
                        ));
                        sink_ports.push(PortId(id));
                        Role::EventOut(sinks.len() - 1)
                    }
                    _ => return Err(EngineError::UnsupportedShape { port }),
                };
                if let Some(slot) = roles.get_mut(id) {
                    *slot = Some((index, role));
                }
            }
            for p in descriptor.parameters {
                let port = port_address(address, p.name)?;
                let id = ports.binary_search(&port).unwrap_or(usize::MAX);
                if let Some(r) = port_rows.get_mut(id) {
                    *r = 1;
                }
                let initial = instance
                    .parameters
                    .get(p.name)
                    .copied()
                    .unwrap_or(p.default);
                params.push(Param {
                    port: PortId(id),
                    base: Base::new(initial),
                    combine: p.combine,
                    range: p.range,
                    modulation: Vec::new(),
                    held_modulation: None,
                    events: Vec::new(),
                });
                param_values.push(effective(initial, None, p.combine, p.range));
                if let Some(slot) = roles.get_mut(id) {
                    *slot = Some((index, Role::Param(params.len() - 1)));
                }
            }

            slots.push(Slot {
                feedthrough: descriptor.feedthrough,
                sink: descriptor.sink,
                source: descriptor.source,
                external: if descriptor.source.is_some() {
                    let rows = output_audio.len() - starts.2;
                    external_rows += rows;
                    external_rows - rows..external_rows
                } else {
                    external_rows..external_rows
                },
                latent: descriptor.latency.is_some(),
                latency: descriptor.latency,
                latent_frames: 0,
                result_words: match (&primitive, survivor) {
                    (Some(Primitive::StateOutput(module)), _) if descriptor.latency.is_some() => {
                        module.result_words()
                    }
                    (_, Some(o)) => old
                        .and_then(|old| old.cells.slots.get().get(o))
                        .map_or(0, |s| s.result_words),
                    _ => 0,
                },
                signal_in: starts.0..signal_inputs,
                event_in: starts.1..event_inputs.len(),
                signal_out: starts.2..output_audio.len(),
                event_out: starts.3..sinks.len(),
                params: starts.4..params.len(),
                suspended: false,
                fault: None,
                // An instance added by a swap fades in like a resume (§12).
                fade: if old.is_some() && survivor.is_none() {
                    Fade::In(0)
                } else {
                    Fade::None
                },
                discards: 0,
                suspension_discards: 0,
                edited_at: None,
                // Sized below, once every connection is known.
                events: Vec::new(),
                ends: Vec::new(),
                divisor,
                hold: if divisor > 1 {
                    vec![0.0; output_audio.len() - starts.2]
                } else {
                    Vec::new()
                },
                // A survivor takes the new plan's table (ADR 0028 §4).
                table: instance.table.clone(),
                // Set below, once every connection is known.
                connected: vec![false; descriptor.ports.len()],
                // Set below for a survivor, against the old plan.
                sources_changed: vec![false; descriptor.ports.len()],
                fresh: false,
                group: None,
                asleep: false,
            });
            primitives.push(primitive);
            types.push(kind);
            instances.push(address.clone());
        }

        // Sources, in the plan's canonical order (ADR 0016 §3, §4).
        let role_of = |port: &PortAddress| {
            let id = ports.binary_search(port).ok()?;
            Some((id, roles.get(id).copied().flatten()?))
        };
        let mut signal_sources: Vec<Vec<(usize, f64)>> = vec![Vec::new(); signal_inputs];
        let mut edges = Vec::new();
        for (target, sources) in &plan.sources {
            for source in sources {
                let invalid = || EngineError::InvalidConnection {
                    from: source.from.clone(),
                    to: target.clone(),
                };
                let (Some((to_id, (to, target_role))), Some((from_id, (from, source_role)))) =
                    (role_of(target), role_of(&source.from))
                else {
                    return Err(invalid());
                };
                // A signal or a vector: element-wise, equal shapes only.
                let rows = source.shape.rows();
                let same = |id: usize| port_rows.get(id) == Some(&rows);
                match (target_role, source_role, source.shape) {
                    (Role::SignalIn(k), Role::SignalOut(o), shape)
                        if shape.is_signal() && same(to_id) && same(from_id) =>
                    {
                        for e in 0..rows {
                            signal_sources
                                .get_mut(k + e)
                                .ok_or_else(invalid)?
                                .push((o + e, source.scale));
                        }
                    }
                    (Role::EventIn(k), Role::EventOut(s), PortShape::Events) => add_event_source(
                        &mut event_inputs.get_mut(k).ok_or_else(invalid)?.sources,
                        s,
                        PortId(from_id),
                    ),
                    (Role::Param(j), Role::SignalOut(o), PortShape::Signal) => params
                        .get_mut(j)
                        .ok_or_else(invalid)?
                        .modulation
                        .push((o, source.scale)),
                    (Role::Param(j), Role::EventOut(s), PortShape::Events) => add_event_source(
                        &mut params.get_mut(j).ok_or_else(invalid)?.events,
                        s,
                        PortId(from_id),
                    ),
                    _ => return Err(invalid()),
                }
                // ADR 0033: the target port has a connection.
                if let Some(flag) = plan
                    .instances
                    .get(to)
                    .and_then(|i| {
                        i.descriptor
                            .ports
                            .iter()
                            .position(|p| p.name == target.port())
                    })
                    .and_then(|port| slots.get_mut(to)?.connected.get_mut(port))
                {
                    *flag = true;
                }
                edges.push((from, to));
            }
        }

        // ADR 0037 §6: each port's sources as (source port, scale), and a
        // survivor's ports whose sources differ from the old plan's.
        let incoming: BTreeMap<PortAddress, Vec<(PortAddress, u64)>> = plan
            .sources
            .iter()
            .map(|(target, sources)| {
                let list = sources
                    .iter()
                    .map(|s| (s.from.clone(), s.scale.to_bits()))
                    .collect();
                (target.clone(), list)
            })
            .collect();
        if let Some(old) = old {
            for &(n, _) in &survivors {
                let (Some(instance), Some(slot)) = (plan.instances.get(n), slots.get_mut(n)) else {
                    continue;
                };
                for (p, port) in instance.descriptor.ports.iter().enumerate() {
                    if port.direction != Direction::In {
                        continue;
                    }
                    let address = port_address(&instance.address, port.name)?;
                    let now = incoming.get(&address).map_or(&[][..], Vec::as_slice);
                    let before = old.incoming.get(&address).map_or(&[][..], Vec::as_slice);
                    if now != before
                        && let Some(flag) = slot.sources_changed.get_mut(p)
                    {
                        *flag = true;
                        slot.fresh = true;
                    }
                }
            }
        }

        // The schedule: every instance once, each direct source before its
        // receivers (a state-output source's output is known before the frame).
        if plan.schedule.len() != plan.instances.len() {
            return Err(EngineError::InvalidSchedule);
        }
        let mut position = vec![usize::MAX; plan.instances.len()];
        for (at, address) in plan.schedule.iter().enumerate() {
            let slot = instance_ids
                .get(address)
                .and_then(|&i| position.get_mut(i))
                .ok_or(EngineError::InvalidSchedule)?;
            if *slot != usize::MAX {
                return Err(EngineError::InvalidSchedule);
            }
            *slot = at;
        }
        for &(from, to) in &edges {
            let direct = slots
                .get(from)
                .is_some_and(|s| s.feedthrough == Feedthrough::Direct);
            if direct && position.get(from) >= position.get(to) {
                return Err(EngineError::InvalidSchedule);
            }
        }
        let direct: Vec<bool> = slots
            .iter()
            .map(|s| s.feedthrough == Feedthrough::Direct)
            .collect();
        let (groups, specs) = sleep_groups(
            plan,
            &slots,
            (&roles, &ports),
            &signal_sources,
            &params,
            &event_inputs,
        )?;
        for (g, group) in groups.iter().enumerate() {
            for &m in &group.members {
                if let Some(slot) = slots.get_mut(m) {
                    slot.group = Some(g);
                }
            }
        }
        let Some(units) = grouped(slots.len(), &edges, &position, &direct, &specs) else {
            return Err(groups.first().map_or(EngineError::InvalidSchedule, |g| {
                EngineError::InvalidSleepGroup {
                    members: g.key.0.clone(),
                }
            }));
        };
        let mut boundary = vec![false; output_audio.len()];
        for group in &groups {
            for &(_, o) in &group.boundary {
                if let Some(flag) = boundary.get_mut(o) {
                    *flag = true;
                }
            }
        }
        // Every group starts awake; one in both plans keeps its state at the
        // commit (§17 "Swaps").
        let group_states: Vec<GroupState> = groups.iter().map(|_| GroupState::default()).collect();
        let kept_groups: Vec<(usize, usize)> = old.map_or_else(Vec::new, |old| {
            groups
                .iter()
                .enumerate()
                .filter_map(|(n, group)| {
                    Some((n, old.groups.iter().position(|g| g.key == group.key)?))
                })
                .collect()
        });

        // Buffer bounds, over any K consecutive frames (K the block capacity).
        // X(t): the most up-front externals stamped for target t of this plan;
        // X_tot: the most stamped for this plan's targets in total.
        let window = capacity as u64;
        let mut stamped: Vec<(usize, u64)> = upfront
            .iter()
            .filter_map(|e| Some((ports.binary_search(&e.target).ok()?, e.frame.0)))
            .collect();
        stamped.sort_unstable();
        let mut most_per_target = vec![0usize; ports.len()];
        for group in stamped.chunk_by(|a, b| a.0 == b.0) {
            let frames: Vec<u64> = group.iter().map(|&(_, frame)| frame).collect();
            if let Some(most) = group.first().and_then(|g| most_per_target.get_mut(g.0)) {
                *most = most_within(&frames, window);
            }
        }
        let mut frames: Vec<u64> = stamped.iter().map(|&(_, frame)| frame).collect();
        frames.sort_unstable();
        let most_in_total = most_within(&frames, window);
        // Per instance: Σ over its event inputs t of X(t) + 16·K · (t's event
        // connections, duplicates included), plus the push queue's capacity Q
        // when it has event inputs: all its pushed events of a block come
        // from that queue. A sink keeps at most 16 events per frame, and each
        // connection delivers each once, so a block never exceeds it.
        for slot in &mut slots {
            let inputs = event_inputs.get(slot.event_in.clone()).unwrap_or(&[]);
            let pushed = if inputs.is_empty() {
                0
            } else {
                config.queue_capacity
            };
            let capacity: usize = inputs
                .iter()
                .map(|input| {
                    most_per_target.get(input.port.0).copied().unwrap_or(0)
                        + EVENTS_PER_FRAME * capacity * connections(&input.sources)
                })
                .sum::<usize>()
                + pushed;
            slot.events = Vec::with_capacity(capacity);
            slot.ends = vec![0; slot.event_in.len()];
        }
        // The log of a block: one swap record, at most one edit per instance
        // and frame, one fault per instance, every staged external (up-front:
        // X_tot, all targets in total; pushed: Q), 16 events per frame per
        // event connection, and a `late_result` per frame per latent instance.
        let event_connections: usize = event_inputs
            .iter()
            .map(|i| connections(&i.sources))
            .sum::<usize>()
            + params.iter().map(|p| connections(&p.events)).sum::<usize>();
        let log_capacity = 1
            + slots.len() * capacity
            + slots.len()
            + slots.iter().filter(|s| s.latent).count() * capacity
            + most_in_total
            + config.queue_capacity
            + EVENTS_PER_FRAME * capacity * event_connections;
        let log = Vec::with_capacity(log_capacity);
        let log_order = Vec::with_capacity(log.capacity());
        // Delivered results carried in a block (M2.7-4): each latent
        // instance's words, once per of its blocks a block can begin.
        let data_words = |slot: &Slot| match slot.latency {
            Some(l) if config.record_boundary_data && config.realtime => {
                slot.result_words * (capacity / (l.block_frames.max(1) as usize) + 1)
            }
            _ => 0,
        };
        let boundary_data = Vec::with_capacity(slots.iter().map(data_words).sum());

        // The tasks (ADR 0019 §2), from each instance's type's static cost.
        let cost_ns: Vec<f64> = types
            .iter()
            .map(|(name, _)| f64::from(registry.cost(name).unwrap_or(DEFAULT_COST_NS)))
            .collect();
        // In real time, the block's period bounds the worker budget
        // (`tasks::SERIAL_SHARE`, M2.10-6).
        let period_ns = config
            .realtime
            .then(|| config.block_capacity as f64 * 1e9 / f64::from(config.sample_rate.max(1)));
        let tasks = tasks(
            &units,
            &cost_ns,
            slots.len(),
            config.schedule.task_min_ns,
            config.threads.clamp(1, MAX_THREADS),
            config.block_capacity,
            period_ns,
        );

        // One lane per thread: one call's buffers (the most ports and
        // parameters of any instance) and a parameter's modulation per frame.
        let threads = config.threads.clamp(1, MAX_THREADS);
        let most = |len: fn(&Slot) -> usize| slots.iter().map(len).max().unwrap_or(0);
        let lanes = (0..threads)
            .map(|_| Lane {
                call_signals: vec![0.0; most(|s| s.signal_in.len()) * capacity],
                call_params: vec![0.0; most(|s| s.params.len()) * capacity],
                call_outputs: vec![0.0; most(|s| s.signal_out.len()) * capacity],
                call_external: vec![0.0; most(|s| s.external.len()) * capacity],
                modulation: vec![0.0; capacity],
                saved_params: Vec::with_capacity(most(|s| s.params.len())),
                saved: Saved::default(),
            })
            .collect();
        // One log per task when there are workers: each instance's fault,
        // 16 events per frame per event connection into it and a latent
        // instance's `late_result` per frame, plus
        // `task_spare(K)` staged externals (a segment with more for one task
        // runs on the calling thread, `Engine::parallel`).
        let mut outs = Vec::new();
        if threads > 1 {
            let mut bound = vec![task_spare(capacity); tasks.len()];
            let mut words = vec![0usize; tasks.len()];
            for (i, slot) in slots.iter().enumerate() {
                let inputs = event_inputs.get(slot.event_in.clone()).unwrap_or(&[]);
                let targets = params.get(slot.params.clone()).unwrap_or(&[]);
                let into = inputs
                    .iter()
                    .map(|i| connections(&i.sources))
                    .sum::<usize>()
                    + targets
                        .iter()
                        .map(|p| connections(&p.events))
                        .sum::<usize>();
                let t = tasks.instance_task.get(i).copied().unwrap_or(0) as usize;
                if let Some(b) = bound.get_mut(t) {
                    *b += 1 + EVENTS_PER_FRAME * capacity * into;
                    if slot.latent {
                        *b += capacity;
                    }
                }
                if let Some(w) = words.get_mut(t) {
                    *w += data_words(slot);
                }
            }
            outs = bound
                .into_iter()
                .zip(words)
                .map(|(b, w)| Out {
                    log: Vec::with_capacity(b),
                    boundary_data: Vec::with_capacity(w),
                    ..Out::default()
                })
                .collect();
        }

        let owners = |range: fn(&Slot) -> Span<usize>, len: usize| {
            let mut owner = vec![0u32; len];
            for (i, slot) in slots.iter().enumerate() {
                for o in range(slot) {
                    if let Some(w) = owner.get_mut(o) {
                        *w = i as u32;
                    }
                }
            }
            owner
        };
        let outputs = output_audio.len();
        let output_owner = owners(|s| s.signal_out.clone(), outputs);
        let sink_owner = owners(|s| s.event_out.clone(), sinks.len());
        let cells = PlanCells::new(Parts {
            capacity,
            layout: slots
                .iter()
                .map(|s| Layout {
                    signal_in: s.signal_in.clone(),
                    signal_out: s.signal_out.clone(),
                    event_out: s.event_out.clone(),
                    params: s.params.clone(),
                })
                .collect(),
            instance_task: tasks.instance_task.clone(),
            primitives,
            outputs: vec![0.0; outputs * capacity],
            output_owner,
            held: vec![0.0; outputs],
            signal_in: vec![0.0; signal_inputs * capacity],
            param_rows: vec![0.0; param_values.len() * capacity],
            emitted: (0..sinks.len())
                .map(|_| Vec::with_capacity(EVENTS_PER_FRAME * capacity))
                .collect(),
            sinks,
            sink_owner,
            params,
            slots,
            lanes,
            outs,
            preds: tasks.preds.clone(),
            successors: tasks.successors.clone(),
        });

        let state = PlanState {
            last_edit: vec![None; instances.len()],
            instances,
            instance_ids,
            types,
            ports,
            roles,
            units,
            tasks,
            groups,
            group_states,
            kept_groups,
            boundary,
            capacity,
            signal_in: vec![0.0; signal_inputs],
            external: vec![0.0; external_rows * capacity],
            signal_sources,
            outputs: vec![0.0; outputs],
            output_audio,
            output_ports,
            sink_ports,
            event_inputs,
            param_values,
            incoming,
            cells,
            out: Out {
                log,
                boundary_data,
                ..Out::default()
            },
            log_order,
        };
        Ok((state, survivors))
    }

    /// The structural mirror of `plan`: built like the engine's own state,
    /// with its primitives dropped (control-thread code; it allocates).
    pub(crate) fn mirror(
        plan: &ExecutionPlan,
        registry: &Registry,
        config: EngineConfig,
    ) -> Result<PlanState, EngineError> {
        let (mut state, _) = PlanState::build(plan, registry, config, &[], None, 0)?;
        for primitive in state.cells.primitives.get_mut() {
            *primitive = None;
        }
        Ok(state)
    }

    /// The plan's sinks, in instance order ([`InstanceId`]): each instance whose descriptor
    /// declares a sink kind, with its kind and number of signal inputs.
    pub(crate) fn sinks(&self) -> Vec<(InstanceAddress, SinkKind, usize)> {
        let slots = self.cells.slots.get();
        slots
            .iter()
            .zip(&self.instances)
            .filter_map(|(slot, address)| Some((address.clone(), slot.sink?, slot.signal_in.len())))
            .collect()
    }

    /// `record`, written by this plan, with addresses.
    pub(crate) fn line(&self, record: &LogRecord) -> Option<LogLine<'_>> {
        let source = |source| match source {
            LogSource::External { sequence } => Some(LineSource::External { sequence }),
            LogSource::Port(id) => Some(LineSource::Port(self.ports.get(id.0)?)),
        };
        Some(match *record {
            LogRecord::Swap {
                frame,
                version,
                plan_version,
            } => LogLine::Swap {
                frame,
                version,
                plan_version,
            },
            LogRecord::Event {
                frame,
                target,
                payload,
                source: from,
            } => LogLine::Event {
                frame,
                target: self.ports.get(target.0)?,
                payload,
                source: source(from)?,
            },
            LogRecord::Discard {
                frame,
                target,
                payload,
                source: from,
                reason,
            } => LogLine::Discard {
                frame,
                target: self.ports.get(target.0)?,
                payload,
                source: source(from)?,
                reason,
            },
            LogRecord::Suspend { frame, instance } => LogLine::Suspend {
                frame,
                address: self.instances.get(instance.0)?,
            },
            LogRecord::Resume {
                frame,
                instance,
                discarded,
            } => LogLine::Resume {
                frame,
                address: self.instances.get(instance.0)?,
                discarded,
            },
            LogRecord::Fault {
                frame,
                instance,
                port,
                reason,
                cause,
            } => LogLine::Fault {
                frame,
                address: self.instances.get(instance.0)?,
                // A fault of an instance without outputs (a `panic`, or a
                // `late_result`) names no port; its line is still written
                // (`docs/semantics.md` §9, §14).
                port: self.ports.get(port.0),
                reason,
                cause,
            },
            // Not a line of `log.jsonl`: it goes to `ControlSink::boundary`.
            LogRecord::Delivered { .. } => return None,
        })
    }

    /// The address of instance `instance` of this plan.
    pub(crate) fn instance_address(&self, instance: InstanceId) -> Option<&InstanceAddress> {
        self.instances.get(instance.0)
    }

    /// The id and role of `port`.
    /// The address of parameter `j` (in [`Engine::parameter_at`] order).
    /// Sleep group `g`'s members address.
    pub(crate) fn group_members(&self, g: usize) -> Option<&InstanceAddress> {
        self.groups.get(g).map(|group| &group.key.0)
    }

    pub(crate) fn parameter_port(&self, j: usize) -> Option<&PortAddress> {
        self.ports.get(self.cells.params.get().get(j)?.port.0)
    }

    pub(super) fn role_of(&self, port: &PortAddress) -> Option<(usize, Role)> {
        let id = self.ports.binary_search(port).ok()?;
        Some((id, self.roles.get(id).copied().flatten()?.1))
    }

    /// Applies one edit at `frame` (ADR 0016 §1a). A suspend holds every output
    /// at its frame *s* − 1 value and starts the fade-out of `audio` outputs; a
    /// resume starts their fade-in from 0. Neither affects a muted instance's
    /// outputs. An edit that does not fit the instance's state is discarded.
    pub(super) fn apply_edit(
        &mut self,
        discards: &mut InputDiscards,
        log_overflows: &mut u64,
        address: &InstanceAddress,
        kind: EditKind,
        frame: Frame,
        pushed: bool,
    ) {
        let Some(&i) = self.instance_ids.get(address) else {
            discards.unrouted = discards.unrouted.saturating_add(1);
            return;
        };
        let Some(slot) = self.cells.slots.get_mut().get_mut(i) else {
            return;
        };
        let held = self.cells.held.get_mut();
        let fits = match kind {
            EditKind::Suspend => !slot.suspended,
            EditKind::Resume => slot.suspended,
        };
        if !fits || slot.edited_at == Some(frame) {
            discards.invalid = discards.invalid.saturating_add(1);
            return;
        }
        slot.edited_at = Some(frame);
        // An asleep member's fade runs frame by frame again.
        if let Some(state) = slot.group.and_then(|g| self.group_states.get(g)) {
            state.rested.store(false, Ordering::Relaxed);
        }
        let instance = InstanceId(i);
        let record = match kind {
            EditKind::Suspend => {
                slot.suspended = true;
                slot.suspension_discards = 0;
                if slot.fault.is_none() {
                    for o in slot.signal_out.clone() {
                        if let (Some(held), Some(&out)) = (held.get_mut(o), self.outputs.get(o)) {
                            *held = out;
                        }
                    }
                    slot.fade = Fade::Out(0);
                }
                LogRecord::Suspend { frame, instance }
            }
            EditKind::Resume => {
                slot.suspended = false;
                if slot.fault.is_none() {
                    slot.fade = Fade::In(0);
                }
                LogRecord::Resume {
                    frame,
                    instance,
                    discarded: slot.suspension_discards,
                }
            }
        };
        // What `suspend`/`resume` check against; a later scheduled edit stays.
        if pushed
            && let Some(last) = self.last_edit.get_mut(i)
            && last.is_none_or(|(_, previous)| previous <= frame)
        {
            *last = Some((kind, frame));
        }
        push_record(&mut self.out.log, log_overflows, record);
    }
}

/// The state a survivor carries from `old` instance `o` into `new` instance
/// `n`: its primitive (moved), suspension, fade and fault state, outputs as
/// readers see them, held values, event sinks and parameter bases with their
/// ramps. Both have the same descriptor, so their ranges have equal lengths.
/// Every port's role (by [`PortId`]) and the ports, in address order.
pub(super) type Roles<'a> = (&'a [Option<(usize, Role)>], &'a [PortAddress]);

/// The plan's sleep groups (ADR 0044 §11) as the engine runs them, and as
/// [`grouped`] condenses them: each group's members (every instance under
/// its address), its driver's output row and instance, its boundary
/// outputs (member rows an instance outside reads, as a signal or as
/// modulation) and its members' event inputs with their sources.
pub(super) fn sleep_groups(
    plan: &ExecutionPlan,
    slots: &[Slot],
    (roles, ports): Roles<'_>,
    signal_sources: &[Vec<(usize, f64)>],
    params: &[Param],
    event_inputs: &[EventInput],
) -> Result<(Vec<Group>, Vec<GroupSpec>), EngineError> {
    let mut groups = Vec::with_capacity(plan.sleep_groups.len());
    let mut specs = Vec::with_capacity(plan.sleep_groups.len());
    let output_owner = |o: usize| slots.iter().position(|s| s.signal_out.contains(&o));
    let sink_owner = |k: usize| slots.iter().position(|s| s.event_out.contains(&k));
    for declared in &plan.sleep_groups {
        let invalid = || EngineError::InvalidSleepGroup {
            members: declared.members.clone(),
        };
        let members: Vec<usize> = plan
            .instances
            .iter()
            .enumerate()
            .filter(|(_, i)| declared.contains(&i.address))
            .map(|(m, _)| m)
            .collect();
        let id = ports
            .binary_search(&declared.driver)
            .map_err(|_| invalid())?;
        let Some(Some((driver_instance, Role::SignalOut(driver)))) = roles.get(id).copied() else {
            return Err(invalid());
        };
        if members.is_empty() || members.contains(&driver_instance) || declared.rest == 0 {
            return Err(invalid());
        }
        let member = |i: Option<usize>| i.is_some_and(|i| members.binary_search(&i).is_ok());
        let mut boundary = BTreeSet::new();
        for (i, slot) in slots.iter().enumerate() {
            if member(Some(i)) {
                continue;
            }
            let read = slot
                .signal_in
                .clone()
                .flat_map(|k| signal_sources.get(k).into_iter().flatten())
                .map(|&(o, _)| o)
                .chain(
                    params
                        .get(slot.params.clone())
                        .unwrap_or(&[])
                        .iter()
                        .flat_map(|p| p.modulation.iter().map(|&(o, _)| o)),
                );
            for o in read {
                if let Some(owner) = output_owner(o).filter(|&m| member(Some(m))) {
                    boundary.insert((owner, o));
                }
            }
        }
        let mut inputs = Vec::new();
        for &m in &members {
            let Some(slot) = slots.get(m) else {
                continue;
            };
            for input in event_inputs.get(slot.event_in.clone()).unwrap_or(&[]) {
                let sources = input
                    .sources
                    .iter()
                    .map(|s| (sink_owner(s.sink).unwrap_or(usize::MAX), *s))
                    .collect();
                inputs.push((input.port, sources));
            }
        }
        let mut member_params = Vec::new();
        let mut param_sources = BTreeSet::new();
        for &m in &members {
            for param in slots
                .get(m)
                .and_then(|s| params.get(s.params.clone()))
                .unwrap_or(&[])
            {
                member_params.push(param.port);
                for source in &param.events {
                    if !member(sink_owner(source.sink)) {
                        param_sources.insert(source.sink);
                    }
                }
            }
        }
        specs.push(GroupSpec {
            members: members.clone(),
            driver: driver_instance,
        });
        groups.push(Group {
            key: (
                declared.members.clone(),
                declared.driver.clone(),
                declared.rest,
            ),
            members,
            driver,
            rest: declared.rest,
            boundary: boundary.into_iter().collect(),
            inputs,
            params: member_params,
            param_sources: param_sources.into_iter().collect(),
        });
    }
    Ok((groups, specs))
}

pub(super) fn move_instance(new: &mut PlanState, old: &mut PlanState, n: usize, o: usize) {
    let (nc, oc) = (&mut new.cells, &mut old.cells);
    if let (Some(a), Some(b)) = (
        nc.primitives.get_mut().get_mut(n),
        oc.primitives.get_mut().get_mut(o),
    ) {
        mem::swap(a, b);
    }
    if let (Some(a), Some(&b)) = (new.last_edit.get_mut(n), old.last_edit.get(o)) {
        *a = b;
    }
    let (Some(ns), Some(os)) = (nc.slots.get_mut().get_mut(n), oc.slots.get().get(o)) else {
        return;
    };
    ns.suspended = os.suspended;
    ns.latent_frames = os.latent_frames;
    ns.result_words = os.result_words;
    ns.fault = os.fault;
    ns.fade = os.fade;
    ns.discards = os.discards;
    ns.suspension_discards = os.suspension_discards;
    ns.edited_at = os.edited_at;
    // A change its calls have not seen yet (it was suspended, or between
    // ticks) stays to be seen with this swap's.
    if os.fresh {
        for (a, &b) in ns.sources_changed.iter_mut().zip(&os.sources_changed) {
            *a |= b;
        }
        ns.fresh = true;
    }
    for (a, &b) in ns.hold.iter_mut().zip(&os.hold) {
        *a = b;
    }
    let outputs = ns.signal_out.clone().zip(os.signal_out.clone());
    let events = ns.event_out.clone().zip(os.event_out.clone());
    let params = ns.params.clone().zip(os.params.clone());
    for (a, b) in outputs {
        copy(&mut new.outputs, &old.outputs, a, b);
        copy(nc.held.get_mut(), oc.held.get(), a, b);
    }
    for (a, b) in events {
        if let (Some(x), Some(y)) = (nc.sinks.get_mut().get_mut(a), oc.sinks.get_mut().get_mut(b)) {
            mem::swap(x, y);
        }
    }
    for (a, b) in params {
        if let (Some(x), Some(y)) = (nc.params.get_mut().get_mut(a), oc.params.get().get(b)) {
            x.base = y.base;
        }
        copy(&mut new.param_values, &old.param_values, a, b);
    }
}

pub(super) fn copy<T: Copy>(to: &mut [T], from: &[T], a: usize, b: usize) {
    if let (Some(x), Some(&y)) = (to.get_mut(a), from.get(b)) {
        *x = y;
    }
}
