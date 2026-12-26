//! The groups that sleep together, and instances moved into a new plan.

use super::PlanState;
use crate::engine::*;

/// The state a survivor carries from `old` instance `o` into `new` instance
/// `n`: its primitive (moved), suspension, fade and fault state, outputs as
/// readers see them, held values, event sinks and parameter bases with their
/// ramps. Both have the same descriptor, so their ranges have equal lengths.
/// Every port's role (by [`PortId`]) and the ports, in address order.
pub(in crate::engine) type Roles<'a> = (&'a [Option<(usize, Role)>], &'a [PortAddress]);

/// The plan's sleep groups (ADR 0044 §11) as the engine runs them, and as
/// [`grouped`] condenses them: each group's members (every instance under
/// its address), its driver's output row and instance, its boundary
/// outputs (member rows an instance outside reads, as a signal or as
/// modulation) and its members' event inputs with their sources.
pub(in crate::engine) fn sleep_groups(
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

pub(in crate::engine) fn move_instance(
    new: &mut PlanState,
    old: &mut PlanState,
    n: usize,
    o: usize,
) {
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

pub(in crate::engine) fn copy<T: Copy>(to: &mut [T], from: &[T], a: usize, b: usize) {
    if let (Some(x), Some(&y)) = (to.get_mut(a), from.get(b)) {
        *x = y;
    }
}
