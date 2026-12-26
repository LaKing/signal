//! A session played again ([`replay`]), and how it may differ.

use std::collections::BTreeMap;
use std::fmt;

use signal_core::{Frame, InstanceAddress, Registry};
use signal_engine::{
    Engine, EngineConfig, EngineError, ExternalEvent, InputDiscards, Provenance, Scripted,
};
use signal_output::{
    Conversion, Render, RenderError, VectorTap, VectorTrack, render_blocks_tapped_main,
};

use super::boundaries::{BoundaryKind, BoundaryRecord, Device, Here, Machine};
use super::edits::{Command, EditKind};
use super::load::Session;
use super::sources_of;
use super::state::sink_of;
use crate::session_inputs::replay_input;

/// A replayed session.
pub struct Replay {
    /// The audio and log, as `signal render` records them.
    pub render: Render,
    /// Commands at or after the last rendered frame, not applied.
    pub skipped: usize,
    /// How the latent modules' due results were treated (M2.7-4).
    pub boundaries: BoundaryReplay,
    /// Exact replay (M2.7-8): recorded deliveries replayed without a hash to
    /// check them against (a session written before hashes). Their
    /// exactness is unverified; 0 for every session recorded since.
    pub unverified: u64,
    /// Exact replay (M2.7-8): `--trust-provenance` let it run although the
    /// recording's build or machine differ. Its manifest says so.
    pub trusted_provenance: bool,
    /// M2.8-7: the snapshots of [`ReplayOptions::vectors`], one track per
    /// tap: the visual streams the replay reproduces, as the real-time
    /// vector adapter takes them.
    pub vectors: Vec<VectorTrack>,
    /// ADR 0038 §9: the inputs whose records are incomplete, read as 0
    /// where missing ([`ReplayOptions::allow_incomplete`], or an ideal
    /// render); empty when every input was replayed as recorded.
    pub incomplete_inputs: Vec<InstanceAddress>,
}

/// How a replay treated the latent modules' due results
/// (`docs/semantics.md` §15).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundaryReplay {
    /// The session's plans have no latent module: exact and ideal agree.
    NotLatent,
    /// Exact replay: every recorded outcome was applied.
    Exact,
    /// The session has latent modules but no boundary records (written
    /// before them): every result was awaited, an ideal render.
    NotRecorded,
    /// `--ideal`: every result was awaited, whatever was recorded.
    Ideal,
}

impl BoundaryReplay {
    /// Whether the replay is an ideal render: what its manifest says.
    pub fn ideal(self) -> bool {
        matches!(self, BoundaryReplay::NotRecorded | BoundaryReplay::Ideal)
    }
}

/// How to replay a session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReplayOptions {
    /// Frames to render; by default [`Session::default_frames`].
    pub frames: Option<u64>,
    /// The engine's thread count (`EngineConfig::threads`); it never changes
    /// the output.
    pub threads: usize,
    /// Render ideally: await every latent module's result, whatever the
    /// session recorded (`signal replay --ideal`).
    pub ideal: bool,
    /// Replay exactly although the recording's build or machine differ from
    /// [`here`](ReplayOptions::here) (`signal replay --trust-provenance`,
    /// M2.7-8): every recomputed result is still checked against its hash.
    pub trust_provenance: bool,
    /// The replaying build and machine (M2.7-8), compared with the
    /// recording's before an exact replay that must recompute results.
    /// `None`: this build ([`provenance::collect`](crate::provenance::collect),
    /// asked only when the comparison applies) on this machine with no
    /// compute device; a caller whose modules use a GPU names it here.
    pub here: Option<Here>,
    /// M2.8-7: vector outputs to snapshot during the replay
    /// ([`Replay::vectors`]); they only read, the render is unchanged.
    pub vectors: Vec<VectorTap>,
    /// Replay exactly although an input's record is incomplete (`signal
    /// replay --allow-incomplete`, ADR 0038 §9): where it is missing the
    /// source reads 0, and [`Replay::incomplete_inputs`] says so.
    pub allow_incomplete: bool,
}

/// Why a validated session could not be replayed. Validation rules these out,
/// so each is a bug.
#[derive(Debug)]
pub enum ReplayError {
    /// The engine refused the plan, a swap or an edit.
    Engine(EngineError),
    /// The render failed.
    Render(RenderError),
    /// The engine refused a push (its queue was full).
    Refused(String),
    /// The session's boundary records are incomplete (M2.7-4): it cannot be
    /// replayed exactly; an ideal render can.
    IncompleteBoundaries {
        /// Why, as recorded.
        reason: String,
    },
    /// An exact replay asked for more frames than the session recorded: the
    /// frames past its end were never played (M2.7-4).
    BeyondRecordedEnd {
        /// The frames asked for.
        frames: u64,
        /// The session's recorded end.
        end: u64,
    },
    /// Recorded deliveries that this run could not reproduce: the device
    /// lost them, or the module refused the recorded data (M2.7-4).
    Unreproduced {
        /// How many.
        results: u64,
    },
    /// The result of `module`'s due block at frame `block`, recomputed or
    /// injected, differs from the one the performance used (its recorded
    /// hash, M2.7-8): the replay is not the performance. The first such block;
    /// it takes precedence over every other failure of the replay.
    ReplayMismatch {
        /// The latent instance.
        module: InstanceAddress,
        /// The due frame: the first of its block.
        block: Frame,
    },
    /// The session's results must be recomputed (it has no data for them),
    /// but this build or machine is not the recording's (M2.7-8): the exact
    /// replay is refused before it starts.
    ProvenanceMismatch {
        /// What differs, recorded and here.
        differences: Vec<String>,
    },
    /// The recorded outcomes and the replay's due blocks disagree (a bug, or
    /// a changed session).
    BoundaryMismatch {
        /// Due blocks without an outcome plus outcomes without a due block.
        mismatches: u64,
    },
    /// A source of the session's plans has no recorded input (ADR 0038
    /// §9): what it read is unknown, so it cannot be replayed exactly.
    InputNotRecorded {
        /// The source instance.
        address: InstanceAddress,
    },
    /// An input's record is incomplete (ADR 0038 §9).
    IncompleteInput {
        /// The source instance.
        address: InstanceAddress,
        /// Why, as recorded.
        reason: String,
    },
    /// Input had no effect, or a queue or the log overflowed.
    Discarded {
        /// Input the engine discarded.
        discards: InputDiscards,
        /// External events lost to a full staging buffer.
        input_overflows: u64,
        /// Log records lost to a full log.
        log_overflows: u64,
    },
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReplayError::Engine(error) => write!(f, "replay: {error}"),
            ReplayError::Render(error) => write!(f, "replay: {error}"),
            ReplayError::Refused(message) => write!(f, "replay: {message}"),
            ReplayError::IncompleteBoundaries { reason } => write!(
                f,
                "replay: the session's boundary records are incomplete ({reason}): it cannot be replayed exactly; `signal replay --ideal` renders it with every result awaited"
            ),
            ReplayError::BeyondRecordedEnd { frames, end } => write!(
                f,
                "replay: {frames} frames asked for, but the session recorded {end}: an exact replay reproduces only what was played; `signal replay --ideal` renders past the end"
            ),
            ReplayError::Unreproduced { results } => write!(
                f,
                "replay: {results} recorded results of latent modules could not be reproduced on this machine (no device, or another one); record with --record-boundary-data, or render with --ideal"
            ),
            ReplayError::ReplayMismatch { module, block } => write!(
                f,
                "replay: the result of {module}'s block at frame {} differs from the one the performance used (its recorded FNV-1a 64): this machine does not reproduce the performance exactly; `signal replay --ideal` renders it with every result awaited, and a session recorded with `signal play --record-boundary-data` replays exactly anywhere",
                block.0
            ),
            ReplayError::ProvenanceMismatch { differences } => write!(
                f,
                "replay: the session's results of latent modules must be recomputed, but this is not the build and machine that recorded it ({}): an exact replay is refused; `signal replay --ideal` renders it with every result awaited, `--trust-provenance` replays exactly anyway (each result still checked against its recorded hash, and the manifest says so), and a session recorded with `signal play --record-boundary-data` replays exactly anywhere",
                differences.join("; ")
            ),
            ReplayError::InputNotRecorded { address } => write!(
                f,
                "replay: the session did not record what {address} captured (its input record is missing): it cannot be replayed exactly; `signal replay --ideal` renders it with that input as silence"
            ),
            ReplayError::IncompleteInput { address, reason } => write!(
                f,
                "replay: the input record of {address} is incomplete ({reason}): `signal replay --allow-incomplete` replays it with silence where the record is missing"
            ),
            ReplayError::BoundaryMismatch { mismatches } => write!(
                f,
                "replay: the recorded boundary outcomes do not match the replay's due blocks ({mismatches} mismatches)"
            ),
            ReplayError::Discarded {
                discards,
                input_overflows,
                log_overflows,
            } => write!(
                f,
                "replay: the engine discarded input ({} unrouted, {} invalid) or overflowed ({input_overflows} input, {log_overflows} log)",
                discards.unrouted, discards.invalid
            ),
        }
    }
}

impl std::error::Error for ReplayError {}

/// Replays `session` for `frames` frames (by default
/// [`Session::default_frames`]) exactly as it was played: see [`replay_with`].
/// `threads` is the engine's thread count (`EngineConfig::threads`); it
/// never changes the output.
pub fn replay(
    session: &Session,
    registry: &Registry,
    frames: Option<u64>,
    threads: usize,
) -> Result<Replay, ReplayError> {
    let options = ReplayOptions {
        frames,
        threads,
        ..ReplayOptions::default()
    };
    replay_with(session, registry, options)
}

/// Replays `session`: builds the engine from version 0 and, at each frame
/// with commands, commits its swap and pushes its other commands with
/// `push_external`, `push_suspend` and `push_resume`, as a live driver does.
/// It renders in blocks split at those frames (`docs/semantics.md` §13).
///
/// The input queues are sized for the session's busiest frame (queue capacity
/// is not part of the semantics, `docs/semantics.md` §11), and reclaimed
/// before every block. Any discarded input or overflow afterwards is an error.
///
/// With boundary records it is an **exact replay** (`docs/semantics.md`
/// §15): each recorded outcome is pushed with `push_boundary`, a recorded
/// miss is applied without waiting, recorded data is shown, and the audio is
/// stored as the device received it. Incomplete records are an error. Every
/// delivered result, recomputed or injected, is checked against its recorded
/// hash (M2.7-8): the first that differs fails with
/// [`ReplayMismatch`](ReplayError::ReplayMismatch), before any other error.
/// Results to recompute are the recording's only on its build and machine:
/// another one is refused up front
/// ([`ProvenanceMismatch`](ReplayError::ProvenanceMismatch)) unless
/// [`trust_provenance`](ReplayOptions::trust_provenance). With `ideal`, or
/// without records, it is an **ideal render**: every result is awaited, and
/// the manifest says `ideal`.
///
/// Unless ideal, the audio is stored by the session's recorded
/// [`conversion`](Session::conversion), as the device received it, with its
/// clipped samples ([`Render::clipped`]); a session that records none is
/// stored as the device received it only in an exact replay.
pub fn replay_with(
    session: &Session,
    registry: &Registry,
    options: ReplayOptions,
) -> Result<Replay, ReplayError> {
    let frames = options.frames.unwrap_or_else(|| session.default_frames());
    // Frames past the recorded end were never played: nothing to reproduce,
    // whatever the session holds (the review of 99b764b); `ideal` renders
    // past it.
    if !options.ideal
        && let Some(end) = session.frames.filter(|&end| frames > end)
    {
        return Err(ReplayError::BeyondRecordedEnd { frames, end });
    }
    let mode = match (&session.boundaries, options.ideal) {
        (_, true) => BoundaryReplay::Ideal,
        (Some(boundaries), false) if !boundaries.complete => {
            return Err(ReplayError::IncompleteBoundaries {
                reason: boundaries
                    .reason
                    .clone()
                    .unwrap_or_else(|| "records are missing".to_owned()),
            });
        }
        (Some(_), false) => BoundaryReplay::Exact,
        (None, false) if session.latent() => BoundaryReplay::NotRecorded,
        (None, false) => BoundaryReplay::NotLatent,
    };
    // ADR 0038 §9: every source reads its recorded input. Exactly: each
    // must be recorded and complete (or `allow_incomplete`), and no frame
    // past the recorded end; ideally, what was recorded, 0 elsewhere.
    let sources = sources_of(&session.plans);
    let mut incomplete_inputs = Vec::new();
    let mut inputs = Vec::new();
    for (address, channels) in &sources {
        let input = session
            .inputs
            .iter()
            .find(|i| i.address == *address && i.channels == *channels);
        match input {
            None if !options.ideal => {
                return Err(ReplayError::InputNotRecorded {
                    address: address.clone(),
                });
            }
            None => incomplete_inputs.push(address.clone()),
            Some(input) => {
                if !input.complete {
                    if !options.ideal && !options.allow_incomplete {
                        return Err(ReplayError::IncompleteInput {
                            address: address.clone(),
                            reason: input
                                .reason
                                .clone()
                                .unwrap_or_else(|| "frames are missing".to_owned()),
                        });
                    }
                    incomplete_inputs.push(address.clone());
                }
                inputs.push(replay_input(input, EngineConfig::DEFAULT_BLOCK_CAPACITY));
            }
        }
    }
    let script: &[BoundaryRecord] = match (&session.boundaries, mode) {
        (Some(b), BoundaryReplay::Exact) => &b.records,
        _ => &[],
    };
    let script = &script[..script.partition_point(|r| r.frame.0 < frames)];
    // M2.7-8: results the replay must recompute (no recorded data) are the
    // recording's only on its build and machine, checked before it starts.
    let recomputed = script
        .iter()
        .any(|r| matches!(r.outcome, BoundaryKind::Delivered { words: None, .. }));
    let mut trusted = false;
    if let (Some(recorded), true) = (&session.machine, recomputed) {
        let here = options.here.clone().unwrap_or_else(|| Here {
            build: crate::provenance::build(session.versions.first().map_or(&[][..], |p| &p.files)),
            machine: Machine::here(Vec::new()),
        });
        let differences = provenance_differences(&session.provenance, recorded, &here);
        if !differences.is_empty() {
            if !options.trust_provenance {
                return Err(ReplayError::ProvenanceMismatch { differences });
            }
            trusted = true;
        }
    }
    let unverified = script
        .iter()
        .filter(|r| matches!(r.outcome, BoundaryKind::Delivered { fnv1a64: None, .. }))
        .count() as u64;
    let mut externals = BTreeMap::<u64, usize>::new();
    let mut edits = BTreeMap::<u64, usize>::new();
    for edit in &session.edits {
        match edit.command {
            Command::Event { .. } => *externals.entry(edit.frame.0).or_default() += 1,
            Command::Edit { .. } => *edits.entry(edit.frame.0).or_default() += 1,
            Command::Swap { .. } => {}
        }
    }
    let busiest = externals.values().chain(edits.values()).copied().max();
    // Outcomes are pushed up to a block ahead, and wait at most a block more.
    let block = EngineConfig::DEFAULT_BLOCK_CAPACITY;
    let window = 2 * block as u64;
    let mut most_outcomes = 0;
    let mut first = 0;
    for (last, record) in script.iter().enumerate() {
        while script[first].frame.0 + window <= record.frame.0 {
            first += 1;
        }
        most_outcomes = most_outcomes.max(last + 1 - first);
    }
    let config = EngineConfig {
        queue_capacity: busiest
            .unwrap_or(0)
            .max(most_outcomes)
            .max(EngineConfig::DEFAULT_QUEUE_CAPACITY),
        threads: options.threads,
        scripted_boundaries: mode == BoundaryReplay::Exact,
        ..EngineConfig::new(session.sample_rate, session.seed)
    };
    let first = session
        .plans
        .first()
        .ok_or_else(|| ReplayError::Refused("the session has no version 0".to_owned()))?;
    let mut engine =
        Engine::new(first, registry, config, Vec::new()).map_err(ReplayError::Engine)?;

    let mut next = 0usize;
    let mut next_outcome = 0usize;
    let mut refused = None;
    let mut mismatch = None;
    let block = config.block_capacity;
    // ADR 0038: a plan of several play sides replays its main side, which
    // the live run's session recorded; one sink replays as it always did.
    let sinks = first
        .instances
        .iter()
        .filter(|i| matches!(i.descriptor.sink, Some(signal_core::SinkKind::Audio)))
        .count();
    let main = match (sinks > 1, session.versions.first()) {
        (true, Some(project)) => sink_of(project, first).ok().map(|(address, _)| address),
        _ => None,
    };
    let rendered = render_blocks_tapped_main(
        &mut engine,
        frames,
        block,
        |engine| {
            // Before this frame's swap: the mismatch names the plan that ran.
            take_mismatch(engine, &mut mismatch);
            engine.reclaim_externals().for_each(drop);
            engine.reclaim_edits().for_each(drop);
            engine.reclaim_boundaries();
            // The recorded outcomes of the next block, at most.
            let horizon = engine.next_frame().0.saturating_add(block as u64);
            while let Some(record) = script.get(next_outcome) {
                if record.frame.0 >= horizon {
                    break;
                }
                let outcome = match &record.outcome {
                    BoundaryKind::Missed(cause) => Scripted::Missed(*cause),
                    BoundaryKind::Delivered { words, fnv1a64 } => Scripted::Delivered {
                        words: words.as_ref().map(|w| w.clone().into_boxed_slice()),
                        fnv1a64: *fnv1a64,
                    },
                };
                if engine
                    .push_boundary(record.instance.clone(), record.frame, outcome)
                    .is_err()
                {
                    refused.get_or_insert_with(|| "the boundary queue is full".to_owned());
                }
                next_outcome += 1;
            }
            let frame = engine.next_frame();
            let end = next + session.edits[next..].partition_point(|e| e.frame <= frame);
            let batch = &session.edits[next..end];
            next = end;
            for edit in batch {
                if let Command::Swap { version } = edit.command {
                    let plan = usize::try_from(version)
                        .ok()
                        .and_then(|v| session.plans.get(v))
                        .ok_or(EngineError::StaleSwap)?;
                    let mut swap = engine.prepare_swap(plan, registry)?;
                    engine.commit_swap(&mut swap, frame)?;
                    // The vector taps take `session.plans[v]` as the plan of
                    // engine version v.
                    if engine.version() != version {
                        refused.get_or_insert_with(|| {
                            format!(
                                "swap to version {version} is the engine's version {}",
                                engine.version()
                            )
                        });
                    }
                }
            }
            for edit in batch {
                let pushed = match &edit.command {
                    Command::Event { target, payload } => engine
                        .push_external(ExternalEvent {
                            frame: edit.frame,
                            sequence: edit.seq,
                            target: target.clone(),
                            payload: *payload,
                        })
                        .map_err(|e| e.to_string()),
                    Command::Edit { kind, address } => match kind {
                        EditKind::Suspend => engine.push_suspend(address.clone(), edit.frame),
                        EditKind::Resume => engine.push_resume(address.clone(), edit.frame),
                    }
                    .map_err(|e| e.to_string()),
                    Command::Swap { .. } => Ok(()),
                };
                if let Err(message) = pushed {
                    refused.get_or_insert(message);
                }
            }
            let next_edit = session.edits.get(next).map(|e| e.frame);
            let next_record = script.get(next_outcome).map(|r| r.frame);
            Ok([next_edit, next_record].into_iter().flatten().min())
        },
        &options.vectors,
        // The engine runs plan version v as its version v (checked below).
        &session.plans,
        main.as_ref(),
        inputs,
    );
    // The first result that differs from the performance's is the cause of
    // whatever else went wrong after it (M2.7-8): it is reported first.
    take_mismatch(&mut engine, &mut mismatch);
    if let Some((module, block)) = mismatch {
        return Err(ReplayError::ReplayMismatch { module, block });
    }
    let (mut rendered, vectors) = rendered.map_err(ReplayError::Render)?;
    if let Some(message) = refused {
        return Err(ReplayError::Refused(message));
    }
    let discards = engine.input_discards();
    if discards != InputDiscards::default()
        || engine.input_overflows() != 0
        || engine.log_overflows() != 0
    {
        return Err(ReplayError::Discarded {
            discards,
            input_overflows: engine.input_overflows(),
            log_overflows: engine.log_overflows(),
        });
    }
    if engine.boundary_mismatches() != 0 {
        return Err(ReplayError::BoundaryMismatch {
            mismatches: engine.boundary_mismatches(),
        });
    }
    if engine.boundary_unreproduced() != 0 {
        return Err(ReplayError::Unreproduced {
            results: engine.boundary_unreproduced(),
        });
    }
    // The recorded conversion reproduces what the device received; a
    // session written before it records none and replays as before. An
    // ideal render is not what was played.
    match session.conversion {
        Some(conversion) if !mode.ideal() => rendered.conversion = conversion,
        None if mode == BoundaryReplay::Exact => rendered.conversion = Conversion::Device,
        _ => {}
    }
    rendered.ideal = mode.ideal();
    rendered.trust_provenance = trusted;
    Ok(Replay {
        render: rendered,
        skipped: session.edits.len() - next,
        boundaries: mode,
        unverified,
        trusted_provenance: trusted,
        vectors,
        incomplete_inputs,
    })
}

/// Keeps in `first` the engine's hash mismatch (M2.7-8), unless an earlier
/// one is kept already.
fn take_mismatch(engine: &mut Engine, first: &mut Option<(InstanceAddress, Frame)>) {
    if let Some((frame, address)) = engine.take_boundary_hash_mismatch()
        && first.is_none()
    {
        *first = Some((address, frame));
    }
}

/// What differs between the recording's build and machine and `here`
/// (M2.7-8), each as "what: recorded … here …"; empty when they agree. The
/// build is compared as the "another build" warning does, with the dirty
/// flag.
fn provenance_differences(build: &Provenance, machine: &Machine, here: &Here) -> Vec<String> {
    let dirty = |d: Option<bool>| d.map_or("unknown".to_owned(), |d| d.to_string());
    let mut differences = Vec::new();
    let mut compare = |what: &str, recorded: String, now: String| {
        if recorded != now {
            differences.push(format!("{what}: recorded {recorded}, here {now}"));
        }
    };
    compare(
        "revision",
        build.signal_revision.clone(),
        here.build.signal_revision.clone(),
    );
    compare(
        "dirty",
        dirty(build.signal_dirty),
        dirty(here.build.signal_dirty),
    );
    compare(
        "compiler",
        build.rustc_version.clone(),
        here.build.rustc_version.clone(),
    );
    compare(
        "Cargo.lock",
        build.cargo_lock_hash.clone(),
        here.build.cargo_lock_hash.clone(),
    );
    compare(
        "CPU architecture",
        machine.cpu_arch.clone(),
        here.machine.cpu_arch.clone(),
    );
    let devices = |devices: &[Device]| {
        if devices.is_empty() {
            return "none".to_owned();
        }
        devices
            .iter()
            .map(|d| {
                format!(
                    "{} {} (vendor {:#x}, device {:#x}, driver {} {})",
                    d.backend, d.name, d.vendor, d.device_id, d.driver, d.driver_info
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    if machine.devices != here.machine.devices {
        compare(
            "devices",
            devices(&machine.devices),
            devices(&here.machine.devices),
        );
    }
    differences
}
