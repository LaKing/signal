//! A plan swap prepared off the callback: the new plan's state built whole,
//! the instances it takes over matched, before the frame it is taken at.

use super::*;

/// A surviving parameter left without signal sources by a swap whose held
/// modulation is decided at commit (`docs/semantics.md` §12).
#[derive(Debug)]
pub(super) struct Hold {
    /// The parameter in the new plan.
    pub(super) param: usize,
    /// The parameter in the old plan.
    pub(super) old_param: usize,
    /// Its old sources whose instance is absent from the new plan, as a range
    /// of [`PreparedSwap::removed_sources`]. Empty: the old parameter had no
    /// sources either, and any held modulation carries over.
    pub(super) removed: Span<usize>,
}

/// A plan instantiated by [`Engine::prepare_swap`], ready to be committed with
/// [`Engine::commit_swap`]. After the commit it holds the replaced plan, to be
/// dropped off the real-time thread.
#[derive(Debug)]
pub struct PreparedSwap {
    pub(super) plan: PlanState,
    /// (new instance, old instance) for every survivor.
    pub(super) survivors: Vec<(usize, usize)>,
    pub(super) holds: Vec<Hold>,
    /// (old output, scale) of removed modulation sources, in canonical order.
    pub(super) removed_sources: Vec<(usize, f64)>,
    /// The identity of the engine that prepared it.
    pub(super) engine: u64,
    pub(super) from_version: u64,
    pub(super) plan_version: u64,
    pub(super) committed: bool,
}

impl PreparedSwap {
    /// The [`ExecutionPlan::version`] of the plan it swaps in.
    pub fn plan_version(&self) -> u64 {
        self.plan_version
    }

    /// Whether it has been committed: it then holds the replaced plan.
    pub fn is_committed(&self) -> bool {
        self.committed
    }
}

/// Who a prepared swap is for: the engine's identity, the version it must be
/// committed at, and the configuration its plan is built with.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SwapTarget {
    pub(crate) engine: u64,
    pub(crate) version: u64,
    pub(crate) config: EngineConfig,
}

/// [`Engine::prepare_swap`] against `old`, the running plan or its
/// structural mirror: survivors and held modulation depend only on the
/// structure of both plans.
pub(crate) fn prepare_swap(
    old: &PlanState,
    target: SwapTarget,
    upfront: &[ExternalEvent],
    plan: &ExecutionPlan,
    registry: &Registry,
) -> Result<PreparedSwap, EngineError> {
    let (state, survivors) = PlanState::build(
        plan,
        registry,
        target.config,
        upfront,
        Some(old),
        target.version.saturating_add(1),
    )?;

    // Which old instances survive, and the old instance of every output.
    let (old_slots, old_params) = (old.cells.slots.get(), old.cells.params.get());
    let (new_slots, new_params) = (state.cells.slots.get(), state.cells.params.get());
    let mut survives = vec![false; old_slots.len()];
    for &(_, o) in &survivors {
        if let Some(s) = survives.get_mut(o) {
            *s = true;
        }
    }
    let mut owner = vec![usize::MAX; old.outputs.len()];
    for (i, slot) in old_slots.iter().enumerate() {
        for o in slot.signal_out.clone() {
            if let Some(w) = owner.get_mut(o) {
                *w = i;
            }
        }
    }
    // A surviving parameter without signal sources in the new plan holds
    // the modulation of its removed sources (absent from the new plan), or
    // carries an existing hold. Lost sources that survive are a plain
    // disconnect: no hold (§5, §12).
    let mut holds = Vec::new();
    let mut removed_sources = Vec::new();
    for &(n, o) in &survivors {
        let (Some(ns), Some(os)) = (new_slots.get(n), old_slots.get(o)) else {
            continue;
        };
        for (nj, oj) in ns.params.clone().zip(os.params.clone()) {
            let (Some(np), Some(op)) = (new_params.get(nj), old_params.get(oj)) else {
                continue;
            };
            if !np.modulation.is_empty() {
                continue;
            }
            let start = removed_sources.len();
            for &(out, scale) in &op.modulation {
                let removed = owner
                    .get(out)
                    .and_then(|&w| survives.get(w))
                    .is_some_and(|&s| !s);
                if removed {
                    removed_sources.push((out, scale));
                }
            }
            let removed = start..removed_sources.len();
            if !removed.is_empty() || op.modulation.is_empty() {
                holds.push(Hold {
                    param: nj,
                    old_param: oj,
                    removed,
                });
            }
        }
    }

    Ok(PreparedSwap {
        plan: state,
        survivors,
        holds,
        removed_sources,
        engine: target.engine,
        from_version: target.version,
        plan_version: plan.version,
        committed: false,
    })
}
