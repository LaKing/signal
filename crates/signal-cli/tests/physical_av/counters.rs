//! Counters and their consumers across swaps and suspensions.

use signal_core::EventPayload;
use signal_output::VectorTap;

use super::{
    COUNTER_AND_SPARKS, COUNTER_AND_SPARKS2, Step, bits, live, matches_reference, project,
    scripted, set, tap, trigger,
};

/// AC7, a new consumer: one replaced (removed, another added) at frame
/// 1000 applies nothing the counter counted before its first tick (1600):
/// not the 50 events at frame 100 its predecessor applied at tick 800, and
/// not 900 and 1100, at most one tick's worth (`std.count`, "A new or
/// replaced consumer"); the event at 2000 acts at 2400. With the removal
/// protocol (suspend at 700, swap at 940), the suspended consumer skips
/// tick 800 and is removed, and the new one applies nothing at 1600 either.
#[test]
fn a_new_consumer_applies_no_history_at_its_first_tick() {
    let v0 = || {
        project(
            COUNTER_AND_SPARKS,
            "  { from = \"c.window\", to = \"sparks.emit\" },\n",
        )
    };
    let v1 = || {
        project(
            COUNTER_AND_SPARKS2,
            "  { from = \"c.window\", to = \"sparks2.emit\" },\n",
        )
    };
    let taps = [tap("/sparks.life", 64, 800), tap("/sparks2.life", 64, 800)];
    let mut script: Vec<(u64, Step)> = (0..50)
        .map(|_| (100, Step::Event("/c.in", EventPayload::Trigger)))
        .collect();
    script.push((900, Step::Event("/c.in", EventPayload::Trigger)));
    script.push((1000, Step::Swap(1)));
    script.push((1100, Step::Event("/c.in", EventPayload::Trigger)));
    script.push((2000, Step::Event("/c.in", EventPayload::Trigger)));
    let (_, tracks) = scripted(&[v0(), v1()], &script, 3200, &taps);
    let (old, new) = (live(&tracks[0]), live(&tracks[1]));
    assert_eq!(old.get(&800), Some(&50));
    assert_eq!(old.get(&1600), None, "removed");
    assert_eq!(new.get(&1600), Some(&0), "{new:?}");
    assert_eq!(new.get(&2400), Some(&1), "{new:?}");

    let script = vec![
        (700, Step::Suspend("/sparks")),
        (750, Step::Event("/c.in", EventPayload::Trigger)),
        (940, Step::Swap(1)),
        (1000, Step::Event("/c.in", EventPayload::Trigger)),
    ];
    let (_, tracks) = scripted(&[v0(), v1()], &script, 2400, &taps);
    let (old, new) = (live(&tracks[0]), live(&tracks[1]));
    assert_eq!(old.get(&800), Some(&0), "suspended across tick 800");
    assert_eq!(new.get(&1600), Some(&0), "{new:?}");
}

const FAN_OUT: &str = "c = { module = \"std.count\" }\np = { module = \"std.particles\", lifetime_s = 60, gravity = 0 }\nm = { module = \"std.mesh2d\" }\nb = { module = \"std.body2d\", gravity = 0, kick_speed = 0.05 }\nout = { module = \"std.audio_out\" }\n";

const FAN_OUT_WIRING: &str = "  { from = \"c.window\", to = \"p.emit\" },\n  { from = \"c.window\", to = \"p.impulse\" },\n  { from = \"c.window\", to = \"m.strike\" },\n  { from = \"c.window\", to = \"b.kick\" },\n";

fn fan_out_taps() -> [VectorTap; 4] {
    [
        tap("/p.life", 64, 800),
        tap("/p.vel", 128, 800),
        tap("/m.z", 256, 800),
        tap("/b.vel", 12, 800),
    ]
}

/// AC2 (M2.8-10, scenario B of the issue): an event at 700, then the
/// counter suspended at 750 for 40 ticks. Every consumer (emit, impulse,
/// strike, kick) applies it once at tick 800 and nothing more while the
/// counter holds its reading: the particles, the membrane and the bodies
/// equal a run in which the counter is never suspended, at every tick. The
/// event sent while it is suspended is discarded by the engine (logged);
/// after the resume, two new events (non-dyadic values) are applied once.
#[test]
fn a_suspended_counter_applies_its_events_once() {
    let resume = 750 + 40 * 800;
    let script = vec![
        trigger(700, "/c.in"),
        (750, Step::Suspend("/c")),
        trigger(10_000, "/c.in"),
        (resume, Step::Resume("/c")),
        set(resume + 250, "/c.in", 0.1),
        set(resume + 350, "/c.in", 0.2),
    ];
    let reference = vec![
        trigger(700, "/c.in"),
        set(resume + 250, "/c.in", 0.1),
        set(resume + 350, "/c.in", 0.2),
    ];
    let (log, tracks) = matches_reference(
        &[project(FAN_OUT, FAN_OUT_WIRING)],
        &script,
        &reference,
        36_000,
        &fan_out_taps(),
    );
    assert!(
        log.contains(r#""type":"discard","frame":10000,"target":"/c.in""#),
        "{log}"
    );
    let emitted = live(&tracks[0]);
    assert!(
        (800..33_600).step_by(800).all(|t| emitted[&t] == 1),
        "{emitted:?}"
    );
    assert_eq!(emitted[&33_600], 3);
}

/// AC6: the summed values across a suspension are exact at 2⁻³²: the kicks
/// equal those of a run without the suspension (the bodies' velocities, bit
/// for bit), with non-dyadic values before it and after it.
#[test]
fn payloads_across_a_suspension_are_exact() {
    let bodies = "c = { module = \"std.count\" }\nb = { module = \"std.body2d\", gravity = 0, kick_speed = 1 }\nout = { module = \"std.audio_out\" }\n";
    let wiring = "  { from = \"c.window\", to = \"b.kick\" },\n";
    let script = vec![
        set(100, "/c.in", 0.1),
        set(300, "/c.in", 0.2),
        (900, Step::Suspend("/c")),
        set(5_000, "/c.in", 7.0),
        (8_001, Step::Resume("/c")),
        set(8_100, "/c.in", -0.05),
        set(8_200, "/c.in", 1.0 / 3.0),
    ];
    let reference = vec![
        set(100, "/c.in", 0.1),
        set(300, "/c.in", 0.2),
        set(8_100, "/c.in", -0.05),
        set(8_200, "/c.in", 1.0 / 3.0),
    ];
    let (_, tracks) = matches_reference(
        &[project(bodies, wiring)],
        &script,
        &reference,
        10_400,
        &[tap("/b.vel", 12, 800)],
    );
    let vel = |t: u64| tracks[0].snapshots[(t / 800) as usize].1.clone();
    assert_ne!(vel(800), vel(0), "the kick at 800 acted");
    assert_ne!(vel(8_800), vel(8_000), "the kick at 8800 acted");
}

const COUNTER_AND_P: &str = "c = { module = \"std.count\" }\np = { module = \"std.particles\", lifetime_s = 60, gravity = 0 }\nout = { module = \"std.audio_out\" }\n";

const C2_AND_P: &str = "c2 = { module = \"std.count\" }\np = { module = \"std.particles\", lifetime_s = 60, gravity = 0 }\nout = { module = \"std.audio_out\" }\n";

const ONLY_P: &str = "p = { module = \"std.particles\", lifetime_s = 60, gravity = 0 }\nout = { module = \"std.audio_out\" }\n";

const C_TO_P: &str = "  { from = \"c.window\", to = \"p.emit\" },\n";

const C2_TO_P: &str = "  { from = \"c2.window\", to = \"p.emit\" },\n";

/// The removal protocol's fade length at 48 kHz: 5 ms.
pub(super) const F: u64 = 240;

/// AC3: the removal protocol (suspend the counter at *s*, swap at *s* + F)
/// for *s* at every phase of a tick, 1601 to 2400, (2160, 2400] included:
/// (i) replaced by another counter, (ii) removed, (iii) removed and added
/// again at the same address in a later swap. A (1590) is applied once at
/// 1600; B (*s* − 1) once if a tick lies in [*s* − 1, *s* + F), else not at
/// all; the new counter's events before the consumer's first tick of it (D)
/// are not applied, those after it (E) once. Nothing is applied twice; what
/// is lost lies within one tick and only because the counter went.
#[test]
fn the_removal_protocol_never_applies_an_event_twice() {
    let plans_i = [project(COUNTER_AND_P, C_TO_P), project(C2_AND_P, C2_TO_P)];
    let plans_ii = [project(COUNTER_AND_P, C_TO_P), project(ONLY_P, "")];
    let plans_iii = [
        project(COUNTER_AND_P, C_TO_P),
        project(ONLY_P, ""),
        project(COUNTER_AND_P, C_TO_P),
    ];
    let taps = [tap("/p.life", 64, 800)];
    let ceil = |f: u64| f.div_ceil(800) * 800;
    let started = std::time::Instant::now();
    for s in 1601..=2400u64 {
        let b_applied = (s - 1..s + F).any(|f| f % 800 == 0);
        let base = 1 + usize::from(b_applied);
        let prefix = || {
            vec![
                trigger(1590, "/c.in"),
                trigger(s - 1, "/c.in"),
                (s, Step::Suspend("/c")),
                (s + F, Step::Swap(1)),
            ]
        };
        // (i) Replaced: c2 runs from s + F and is first read at t.
        let t = ceil(s + F);
        let mut replaced = prefix();
        replaced.push(trigger(s + F + 1, "/c2.in"));
        replaced.push(trigger(t + 1, "/c2.in"));
        let d_applied = t == s + F;
        // (ii) Removed.
        let removed = prefix();
        // (iii) Added again at s + F + 1 and first read at t3.
        let t3 = ceil(s + F + 1);
        let mut readded = prefix();
        readded.push((s + F + 1, Step::Swap(2)));
        readded.push(trigger(s + F + 2, "/c.in"));
        readded.push(trigger(t3 + 1, "/c.in"));
        readded.sort_by_key(|(f, _)| *f);
        let d3_applied = t3 == s + F + 1;
        for (plans, script, expected) in [
            (&plans_i[..], replaced, base + usize::from(d_applied) + 1),
            (&plans_ii[..], removed, base),
            (&plans_iii[..], readded, base + usize::from(d3_applied) + 1),
        ] {
            let (_, tracks) = scripted(plans, &script, 4001, &taps);
            let counts = live(&tracks[0]);
            assert_eq!(counts[&1600], 1 + usize::from(s == 1601), "s = {s}");
            assert_eq!(counts[&4000], expected, "s = {s}: {counts:?}");
            let mut previous = 0;
            for (&tick, &n) in &counts {
                assert!(n >= previous, "s = {s}: fewer particles at {tick}");
                previous = n;
            }
        }
    }
    println!(
        "the removal protocol at 800 phases x 3 variants: {:?}",
        started.elapsed()
    );

    // Scenario A of the issue: an event at 795, the counter suspended at
    // 1590 and removed at 1830: applied once at 800, not again at 1600.
    let script = vec![
        trigger(795, "/c.in"),
        (1590, Step::Suspend("/c")),
        (1590 + F, Step::Swap(1)),
    ];
    let (_, tracks) = scripted(&plans_ii, &script, 3201, &taps);
    let counts = live(&tracks[0]);
    assert_eq!((counts[&800], counts[&1600], counts[&3200]), (1, 1, 1));
}

/// AC4: a consumer suspended from 700 to 4001, across four ticks, applies
/// every event of that time once, at its first tick after the resume
/// (4800): four emissions and the kicks of a run in which the four events
/// arrive after the resume.
#[test]
fn a_suspended_consumer_applies_every_event_once() {
    let instances = "c = { module = \"std.count\" }\np = { module = \"std.particles\", lifetime_s = 60, gravity = 0 }\nb = { module = \"std.body2d\", gravity = 0, kick_speed = 0.05 }\nout = { module = \"std.audio_out\" }\n";
    let wiring = "  { from = \"c.window\", to = \"p.emit\" },\n  { from = \"c.window\", to = \"b.kick\" },\n";
    let edits = || {
        vec![
            (700, Step::Suspend("/p")),
            (700, Step::Suspend("/b")),
            (4001, Step::Resume("/p")),
            (4001, Step::Resume("/b")),
        ]
    };
    let mut script = edits();
    script.extend([
        trigger(750, "/c.in"),
        trigger(1500, "/c.in"),
        trigger(3000, "/c.in"),
        trigger(4100, "/c.in"),
        trigger(5000, "/c.in"),
    ]);
    script.sort_by_key(|(f, _)| *f);
    let mut reference = edits();
    reference.extend((0..4).map(|_| trigger(4100, "/c.in")));
    reference.push(trigger(5000, "/c.in"));
    reference.sort_by_key(|(f, _)| *f);
    let taps = [
        tap("/p.life", 64, 800),
        tap("/p.vel", 128, 800),
        tap("/b.vel", 12, 800),
    ];
    let plans = [project(instances, wiring)];
    let (_, tracks) = scripted(&plans, &script, 6401, &taps);
    let (_, expected) = scripted(&plans, &reference, 6401, &taps);
    for ((track, expected), tap) in tracks.iter().zip(&expected).zip(&taps) {
        assert_eq!(bits(track), bits(expected), "{}", tap.port);
    }
    let counts = live(&tracks[0]);
    assert_eq!((counts[&4000], counts[&4800], counts[&5600]), (0, 4, 5));
}

/// Finding auditor-2-reconnect-replays-disconnected-period: the kick input
/// disconnected at 1000 (a swap between survivors) and reconnected at
/// 10000 applies nothing the counter counted meanwhile: the bodies equal a
/// run without those events.
#[test]
fn a_reconnected_input_replays_nothing() {
    let instances = "c = { module = \"std.count\" }\nb = { module = \"std.body2d\" }\nout = { module = \"std.audio_out\" }\n";
    let wired = || project(instances, "  { from = \"c.window\", to = \"b.kick\" },\n");
    let script = vec![
        trigger(100, "/c.in"),
        (1000, Step::Swap(1)),
        trigger(2000, "/c.in"),
        trigger(6000, "/c.in"),
        trigger(9000, "/c.in"),
        (10_000, Step::Swap(2)),
        trigger(10_500, "/c.in"),
    ];
    let reference = vec![trigger(100, "/c.in"), trigger(10_500, "/c.in")];
    matches_reference(
        &[wired(), project(instances, ""), wired()],
        &script,
        &reference,
        12_001,
        &[tap("/b.vel", 12, 800)],
    );
}

/// Exception E2 (operator-request:014): a counter suspended at its second
/// frame keeps showing its first frame, so a consumer added later (at
/// 10000) applies that frame's event once, at its first tick, and never
/// again. A counter suspended later in its life gives a new consumer
/// nothing.
#[test]
fn a_new_consumer_meets_a_counter_held_at_its_first_frame() {
    let alone = "c = { module = \"std.count\" }\nout = { module = \"std.audio_out\" }\n";
    let plans = [project(alone, ""), project(COUNTER_AND_P, C_TO_P)];
    let taps = [tap("/p.life", 64, 800)];
    let script = vec![
        set(0, "/c.in", 100.0),
        (1, Step::Suspend("/c")),
        (10_000, Step::Swap(1)),
    ];
    let (_, tracks) = scripted(&plans, &script, 12_001, &taps);
    let counts = live(&tracks[0]);
    assert_eq!((counts[&10_400], counts[&12_000]), (1, 1), "{counts:?}");

    let script = vec![
        trigger(700, "/c.in"),
        (750, Step::Suspend("/c")),
        (10_000, Step::Swap(1)),
    ];
    let (_, tracks) = scripted(&plans, &script, 12_001, &taps);
    let counts = live(&tracks[0]);
    assert_eq!((counts[&10_400], counts[&12_000]), (0, 0), "{counts:?}");
}

/// Exception E1 (operator-request:014): a consumer suspended from 700 to
/// 4001, across its counter's replacement at 1000, loses what the new
/// counter counted before its first tick after the resume (1100 to 3500),
/// and applies nothing twice; the event at 4900 acts at 5600.
#[test]
fn a_consumer_suspended_across_a_counter_replacement() {
    let plans = [project(COUNTER_AND_P, C_TO_P), project(C2_AND_P, C2_TO_P)];
    let script = vec![
        (700, Step::Suspend("/p")),
        (1000, Step::Swap(1)),
        trigger(1100, "/c2.in"),
        trigger(1900, "/c2.in"),
        trigger(2700, "/c2.in"),
        trigger(3500, "/c2.in"),
        (4001, Step::Resume("/p")),
        trigger(4900, "/c2.in"),
    ];
    let (_, tracks) = scripted(&plans, &script, 6401, &[tap("/p.life", 64, 800)]);
    let counts = live(&tracks[0]);
    assert_eq!(
        (counts[&4800], counts[&5600], counts[&6400]),
        (0, 1, 1),
        "{counts:?}"
    );
}

pub(super) const COUNTER_AND_BODIES: &str = "c = { module = \"std.count\" }\nb = { module = \"std.body2d\", gravity = 0, kick_speed = 0.01 }\nout = { module = \"std.audio_out\" }\n";

pub(super) const ONLY_BODIES: &str = "b = { module = \"std.body2d\", gravity = 0, kick_speed = 0.01 }\nout = { module = \"std.audio_out\" }\n";

pub(super) const C_TO_B: &str = "  { from = \"c.window\", to = \"b.kick\" },\n";

/// Finding auditor-1-003 (operator-request:020): a counter removed and
/// added again at the same address, between two ticks of its consumer, is
/// a new counter (its creation generation differs), so the consumer never
/// subtracts one instance's sum from another's. (a) The round-1 script;
/// (b) report 011's, whose two instances have identical first event
/// frames. Both give nothing at the consumer's first tick of the new
/// counter, then its later events once: the bodies equal a run without the
/// edits whose events are the ones applied.
#[test]
fn a_counter_re_added_at_its_address_is_a_new_counter() {
    let plans = [
        project(COUNTER_AND_BODIES, C_TO_B),
        project(ONLY_BODIES, ""),
        project(COUNTER_AND_BODIES, C_TO_B),
    ];
    let taps = [tap("/b.vel", 12, 800)];
    let script = vec![
        set(0, "/c.in", 100.0),
        (10, Step::Suspend("/c")),
        (250, Step::Swap(1)),
        (300, Step::Swap(2)),
        set(400, "/c.in", 1.0),
        set(600, "/c.in", 1.0),
        set(1000, "/c.in", 1.0),
    ];
    let reference = vec![set(0, "/c.in", 100.0), set(1000, "/c.in", 1.0)];
    matches_reference(&plans, &script, &reference, 3201, &taps);

    let script = vec![
        set(0, "/c.in", 100.0),
        set(50, "/c.in", 900.0),
        (100, Step::Suspend("/c")),
        (801, Step::Resume("/c")),
        (802, Step::Suspend("/c")),
        (1042, Step::Swap(1)),
        (1100, Step::Swap(2)),
        set(1100, "/c.in", 100.0),
        set(1200, "/c.in", 1.0),
        set(1300, "/c.in", 1.0),
        set(1700, "/c.in", 1.0),
    ];
    let reference = vec![
        set(0, "/c.in", 100.0),
        set(50, "/c.in", 900.0),
        set(1700, "/c.in", 1.0),
    ];
    matches_reference(&plans, &script, &reference, 3201, &taps);
}

/// The one accepted loss (operator-request:017, M2.8-10): a counter
/// replaced at frame 1000 (a new instance) loses the events it counted
/// after its consumer's last tick (900) and those the new counter counted
/// before the consumer's first tick of it (1100): within one tick. The new
/// counter's event at 1700 acts at 2400.
#[test]
fn a_replaced_counter_loses_at_most_one_tick() {
    let plans = [project(COUNTER_AND_P, C_TO_P), project(C2_AND_P, C2_TO_P)];
    let script = vec![
        trigger(900, "/c.in"),
        (1000, Step::Swap(1)),
        trigger(1100, "/c2.in"),
        trigger(1700, "/c2.in"),
    ];
    let (_, tracks) = scripted(&plans, &script, 2401, &[tap("/p.life", 64, 800)]);
    let counts = live(&tracks[0]);
    assert_eq!(
        (counts[&800], counts[&1600], counts[&2400]),
        (0, 0, 1),
        "{counts:?}"
    );
}
