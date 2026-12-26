//! Suspends, resumes and mutes applied to a plan's state.

use super::PlanState;
use crate::engine::*;

impl PlanState {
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

    pub(in crate::engine) fn role_of(&self, port: &PortAddress) -> Option<(usize, Role)> {
        let id = self.ports.binary_search(port).ok()?;
        Some((id, self.roles.get(id).copied().flatten()?.1))
    }

    /// Applies one edit at `frame` (ADR 0016 §1a). A suspend holds every output
    /// at its frame *s* − 1 value and starts the fade-out of `audio` outputs; a
    /// resume starts their fade-in from 0. Neither affects a muted instance's
    /// outputs. An edit that does not fit the instance's state is discarded.
    pub(in crate::engine) fn apply_edit(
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
