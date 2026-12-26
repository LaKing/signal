//! A scripted session.

use std::path::Path;

use signal_core::{Curve, EventPayload, Frame, Registry};
use signal_engine::{Engine, EngineError, ExternalEvent};
use signal_graph::ExecutionPlan;
use signal_project::Project;

use super::{
    Partition, SESSION_PER_FRAME, assert_no_violation, hashes, partitions, registry, render,
    thread_grid,
};

/// Input pushed during the scripted session.
pub(super) enum Cmd {
    /// An external event and its stamp (earlier than the push: late).
    Event(u64, &'static str, EventPayload),
    Suspend(u64, &'static str),
    Resume(u64, &'static str),
    Swap(usize),
}

/// The scripted session (`tests/fixtures/session/v0..v2`): sets and a ramp
/// pushed ahead to land inside blocks, late events, a structural swap that
/// adds `/osc2`, its suspend-then-remove at the fade's end (`removal`), and a
/// suspend and resume of `/env`. (frame pushed before, command).
fn session_script(removal: u64) -> Vec<(u64, Cmd)> {
    use EventPayload::{Ramp, Set, Trigger};
    vec![
        (0, Cmd::Event(100, "/osc.freq", Set(550.0))),
        (
            0,
            Cmd::Event(
                200,
                "/out.gain",
                Ramp {
                    to: 0.25,
                    frames: 400,
                    curve: Curve::Linear,
                },
            ),
        ),
        (0, Cmd::Event(250, "/env.trigger", Trigger)),
        (300, Cmd::Event(290, "/osc.freq", Set(500.0))),
        (700, Cmd::Event(650, "/env.trigger", Trigger)),
        (1000, Cmd::Swap(1)),
        (1000, Cmd::Event(1000, "/osc.freq", Set(470.0))),
        (1000, Cmd::Event(1000, "/osc2.freq", Set(990.0))),
        (1000, Cmd::Event(1200, "/osc2.freq", Set(330.0))),
        (1000, Cmd::Suspend(1500, "/osc2")),
        (removal, Cmd::Swap(2)),
        (removal, Cmd::Suspend(2500, "/env")),
        (removal, Cmd::Resume(2600, "/env")),
        (2000, Cmd::Event(1990, "/env.trigger", Trigger)),
    ]
}

/// Pushes the session's commands due at the next frame; returns the next
/// command's frame.
fn session_step(
    engine: &mut Engine,
    plans: &[ExecutionPlan],
    registry: &Registry,
    script: &[(u64, Cmd)],
    next: &mut usize,
) -> Result<Option<Frame>, EngineError> {
    engine.reclaim_externals().for_each(drop);
    engine.reclaim_edits().for_each(drop);
    let now = engine.next_frame();
    while let Some((_, cmd)) = script.get(*next).filter(|(at, _)| *at == now.0) {
        *next += 1;
        match *cmd {
            Cmd::Event(stamp, target, payload) => engine
                .push_external(ExternalEvent {
                    frame: Frame(stamp),
                    sequence: *next as u64,
                    target: target.parse().unwrap(),
                    payload,
                })
                .unwrap(),
            Cmd::Suspend(frame, a) => engine
                .push_suspend(a.parse().unwrap(), Frame(frame))
                .unwrap(),
            Cmd::Resume(frame, a) => engine
                .push_resume(a.parse().unwrap(), Frame(frame))
                .unwrap(),
            Cmd::Swap(v) => {
                let mut swap = engine.prepare_swap(&plans[v], registry)?;
                engine.commit_swap(&mut swap, now)?;
            }
        }
    }
    Ok(script.get(*next).map(|(at, _)| Frame(*at)))
}

/// AC1: the scripted session (sets, a structural swap, a suspend-then-remove
/// and late events) at every block size equals the per-frame engine.
#[test]
fn a_scripted_session_is_bit_identical_in_blocks() {
    session_matrix(
        [Partition::PerFrame]
            .into_iter()
            .chain(partitions())
            .map(|p| (p, 1)),
    );
}

/// M2.6-2 AC1: the scripted session on 1, 2, 3, 4 and 8 threads at k = 1, 64
/// and 256 (every segment on the workers, swaps included) likewise.
#[test]
fn a_scripted_session_is_bit_identical_on_threads() {
    session_matrix(thread_grid());
    assert_no_violation();
}

fn session_matrix(runs: impl Iterator<Item = (Partition, usize)>) {
    let registry = registry();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/session");
    let projects: Vec<Project> = (0..3)
        .map(|v| Project::load(&dir.join(format!("v{v}"))).unwrap())
        .collect();
    let plans: Vec<ExecutionPlan> = projects
        .iter()
        .enumerate()
        .map(|(v, project)| {
            let mut plan = project.plan(&registry).unwrap().plan;
            plan.version = v as u64;
            plan
        })
        .collect();
    let (rate, seed) = (projects[0].sample_rate, projects[0].seed);
    // F = 40 frames at 8 kHz.
    let script = session_script(1540);
    let expected = (
        SESSION_PER_FRAME.0.to_owned(),
        SESSION_PER_FRAME.1.to_owned(),
    );
    for (partition, threads) in runs {
        let mut next = 0;
        let rendered = render(
            &plans[0],
            (rate, seed, 3_000),
            partition,
            threads,
            |engine| session_step(engine, &plans, &registry, &script, &mut next),
        );
        assert_eq!(next, script.len());
        assert_eq!(
            hashes(&rendered),
            expected,
            "session, {partition:?}, {threads} threads"
        );
    }
}
