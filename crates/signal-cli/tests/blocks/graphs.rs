//! Loops, and graphs of the core types.

use signal_core::{EventPayload, Frame};
use signal_engine::ExternalEvent;
use signal_project::Project;

use super::{
    Partition, assert_no_violation, hashes, partitions, project, registry, render, thread_grid,
};

/// Renders `project` per frame and in every partition, with parameter events
/// pushed at frames inside the blocks, and requires the same audio and log.
fn loop_matrix(project: &Project, events: &[(u64, &'static str, f64)]) {
    let plan = project.plan(&registry()).unwrap().plan;
    let run = |partition| {
        let mut pushed = false;
        render(&plan, (8_000, 5, 4_000), partition, 1, |engine| {
            if !pushed {
                pushed = true;
                for (n, &(frame, target, value)) in events.iter().enumerate() {
                    engine
                        .push_external(ExternalEvent {
                            frame: Frame(frame),
                            sequence: n as u64,
                            target: target.parse().unwrap(),
                            payload: EventPayload::Set(value),
                        })
                        .unwrap();
                }
            }
            Ok(None)
        })
    };
    let reference = hashes(&run(Partition::PerFrame));
    for partition in partitions() {
        assert_eq!(hashes(&run(partition)), reference, "{partition:?}");
    }
}

/// AC3: a feedback loop through `std.unit_delay` (with a direct gain in the
/// loop) runs in one-frame sub-blocks and matches per-frame exactly.
#[test]
fn a_loop_through_a_unit_delay_matches_per_frame() {
    let project = project(
        "osc = { module = \"std.sine_osc\", freq = 440 }\n\
         sum = { module = \"std.add\" }\n\
         amp = { module = \"std.gain\", db = -1 }\n\
         fb = { module = \"std.unit_delay\" }\n\
         out = { module = \"std.audio_out\" }\n",
        "  { from = \"osc.out\", to = \"sum.a\" },\n\
         \x20 { from = \"fb.out\", to = \"sum.b\", scale = 0.7 },\n\
         \x20 { from = \"sum.out\", to = \"amp.in\" },\n\
         \x20 { from = \"amp.out\", to = \"fb.in\" },\n\
         \x20 { from = \"amp.out\", to = \"out.l\" },\n\
         \x20 { from = \"fb.out\", to = \"out.r\" },\n",
    );
    loop_matrix(
        &project,
        &[(37, "/osc.freq", 880.0), (1_000, "/amp.db", -6.0)],
    );
}

/// AC3: a feedback loop closed by `std.delay` at 1, 2 and 3 frames (0.125 ms
/// per frame at 8 kHz) matches per-frame exactly.
#[test]
fn a_loop_through_std_delay_at_one_to_three_frames_matches_per_frame() {
    for frames in [1.0, 2.0, 3.0] {
        let time_ms = frames * 0.125;
        let project = project(
            &format!(
                "osc = {{ module = \"std.sine_osc\", freq = 300 }}\n\
                 sum = {{ module = \"std.add\" }}\n\
                 dly = {{ module = \"std.delay\", time_ms = {time_ms} }}\n\
                 out = {{ module = \"std.audio_out\" }}\n"
            ),
            "  { from = \"osc.out\", to = \"sum.a\" },\n\
             \x20 { from = \"dly.out\", to = \"sum.b\", scale = 0.6 },\n\
             \x20 { from = \"sum.out\", to = \"dly.in\" },\n\
             \x20 { from = \"sum.out\", to = \"out.l\" },\n\
             \x20 { from = \"dly.out\", to = \"out.r\" },\n",
        );
        loop_matrix(&project, &[(501, "/osc.freq", 450.0)]);
    }
}

/// M2.10-1 AC14: a graph of the new core types (a phase from `std.frames`
/// and `std.sample_rate`, `std.sin_cycles`, `std.compare`, `std.round`,
/// `std.mod`, `std.and`, `std.select` between `std.pow` and `std.div`, and
/// `std.log` into `std.tanh`), with `std.const` values set mid-block, renders
/// the same audio and log per frame, at k = 1, 2, 3, 7, 64, 128, 256 and a
/// random partition, and on 1, 2, 3, 4 and 8 threads at k = 1, 64 and 256.
#[test]
fn a_graph_of_core_types_is_bit_identical_in_blocks_and_on_threads() {
    let project = project(
        "sr = { module = \"std.sample_rate\" }\n\
         n = { module = \"std.frames\" }\n\
         t = { module = \"std.mul\" }\n\
         hz = { module = \"std.const\", value = 220 }\n\
         ph = { module = \"std.mul\" }\n\
         sine = { module = \"std.sin_cycles\" }\n\
         th = { module = \"std.const\", value = 0.3 }\n\
         cmp = { module = \"std.compare\", mode = 4 }\n\
         rnd = { module = \"std.round\" }\n\
         two = { module = \"std.const\", value = 2 }\n\
         par = { module = \"std.mod\" }\n\
         both = { module = \"std.and\" }\n\
         mag = { module = \"std.abs\" }\n\
         ex = { module = \"std.const\", value = 1.5 }\n\
         pw = { module = \"std.pow\" }\n\
         three = { module = \"std.const\", value = 3 }\n\
         third = { module = \"std.div\" }\n\
         sel = { module = \"std.select\" }\n\
         wrap = { module = \"std.const\", value = 0.37 }\n\
         m = { module = \"std.mod\" }\n\
         ln = { module = \"std.log\" }\n\
         sh = { module = \"std.tanh\" }\n\
         out = { module = \"std.audio_out\" }\n",
        "  { from = \"n.lo\", to = \"t.a\" },\n\
         \x20 { from = \"sr.period\", to = \"t.b\" },\n\
         \x20 { from = \"t.out\", to = \"ph.a\" },\n\
         \x20 { from = \"hz.out\", to = \"ph.b\" },\n\
         \x20 { from = \"ph.out\", to = \"sine.in\" },\n\
         \x20 { from = \"sine.out\", to = \"cmp.a\" },\n\
         \x20 { from = \"th.out\", to = \"cmp.b\" },\n\
         \x20 { from = \"ph.out\", to = \"rnd.in\" },\n\
         \x20 { from = \"rnd.out\", to = \"par.a\" },\n\
         \x20 { from = \"two.out\", to = \"par.b\" },\n\
         \x20 { from = \"cmp.out\", to = \"both.a\" },\n\
         \x20 { from = \"par.out\", to = \"both.b\" },\n\
         \x20 { from = \"sine.out\", to = \"mag.in\" },\n\
         \x20 { from = \"mag.out\", to = \"pw.a\" },\n\
         \x20 { from = \"ex.out\", to = \"pw.b\" },\n\
         \x20 { from = \"sine.out\", to = \"third.a\" },\n\
         \x20 { from = \"three.out\", to = \"third.b\" },\n\
         \x20 { from = \"both.out\", to = \"sel.gate\" },\n\
         \x20 { from = \"pw.out\", to = \"sel.a\" },\n\
         \x20 { from = \"third.out\", to = \"sel.b\" },\n\
         \x20 { from = \"ph.out\", to = \"m.a\" },\n\
         \x20 { from = \"wrap.out\", to = \"m.b\" },\n\
         \x20 { from = \"m.out\", to = \"ln.in\" },\n\
         \x20 { from = \"ln.out\", to = \"sh.in\" },\n\
         \x20 { from = \"sel.out\", to = \"out.l\", scale = 0.5 },\n\
         \x20 { from = \"sh.out\", to = \"out.r\", scale = 0.5 },\n",
    );
    let plan = project.plan(&registry()).unwrap().plan;
    let events = [(37, "/hz.value", 330.0), (1_000, "/th.value", -0.2)];
    let run = |partition, threads| {
        let mut pushed = false;
        render(&plan, (8_000, 5, 4_000), partition, threads, |engine| {
            if !pushed {
                pushed = true;
                for (n, &(frame, target, value)) in events.iter().enumerate() {
                    engine
                        .push_external(ExternalEvent {
                            frame: Frame(frame),
                            sequence: n as u64,
                            target: target.parse().unwrap(),
                            payload: EventPayload::Set(value),
                        })
                        .unwrap();
                }
            }
            Ok(None)
        })
    };
    let reference = run(Partition::PerFrame, 1);
    // Neither channel is silent or constant.
    assert_eq!(reference.channels, 2);
    let left: Vec<f64> = reference.samples.iter().step_by(2).copied().collect();
    let right: Vec<f64> = reference
        .samples
        .iter()
        .skip(1)
        .step_by(2)
        .copied()
        .collect();
    assert!(left.iter().any(|&x| x > 0.0) && left.iter().any(|&x| x < 0.0));
    assert!(right.iter().any(|&x| x != right[0]));
    let reference = hashes(&reference);
    let runs = partitions().map(|p| (p, 1)).chain(thread_grid());
    for (partition, threads) in runs {
        assert_eq!(
            hashes(&run(partition, threads)),
            reference,
            "{partition:?}, {threads} threads"
        );
    }
    assert_no_violation();
}

/// M2.10-2 AC8: a graph of core set II renders the same audio and log per
/// frame, in every partition (k = 1, 2, 3, 7, 64, 128, 256 and a random
/// one), and on 1, 2, 3, 4 and 8 threads at k = 1, 64 and 256: phasors (one
/// reset by another's wrap), a counter, an integrator, a buffer written and
/// read by moving taps (Hermite), a wrapping table, two `std.random`s (one
/// triggered through a `std.clock_div`), `std.to_events` into latches
/// directly and through `std.route`, two to_events meeting in one latch
/// through a `std.merge`, the outputs summed by `std.mix` and `std.add`, and
/// pack, vadd, vmul, reduce, index and unpack; with values set mid-block,
/// among them the buffer's `size` (64 to 8 at frame 1 001), which it reads
/// on every frame.
#[test]
fn a_graph_of_core_set_two_is_bit_identical_in_blocks_and_on_threads() {
    let project = project(
        "clk = { module = \"std.phasor\", freq = 50 }\n\
         fast = { module = \"std.phasor\", freq = 330, reset_phase = 0.25 }\n\
         slow = { module = \"std.phasor\", freq = 7 }\n\
         cnt = { module = \"std.counter\", step = 2, modulo = 5 }\n\
         integ = { module = \"std.integrator\", cutoff = 200 }\n\
         rnd = { module = \"std.random\", lo = -1, hi = 1 }\n\
         cd = { module = \"std.clock_div\", divide = 3 }\n\
         rnd2 = { module = \"std.random\" }\n\
         n = { module = \"std.frames\" }\n\
         on = { module = \"std.const\", value = 1 }\n\
         buf = { module = \"std.buffer1k\", size = 64, interp = 2 }\n\
         tab = { module = \"std.table4\", v1 = 1, v2 = -1, v3 = 0.5, wrap = 1, interp = 2 }\n\
         te = { module = \"std.to_events\", threshold = 0.01 }\n\
         te2 = { module = \"std.to_events\", on_change = 0 }\n\
         lat = { module = \"std.latch\" }\n\
         rt = { module = \"std.route\" }\n\
         la = { module = \"std.latch\" }\n\
         lb = { module = \"std.latch\" }\n\
         pk = { module = \"std.pack4\" }\n\
         vs = { module = \"std.vadd4\" }\n\
         vm = { module = \"std.vmul4\" }\n\
         red = { module = \"std.reduce4\" }\n\
         ix = { module = \"std.index4\" }\n\
         up = { module = \"std.unpack4\" }\n\
         lm = { module = \"std.merge\" }\n\
         l1 = { module = \"std.mix\" }\n\
         l2 = { module = \"std.mix\" }\n\
         l = { module = \"std.add\" }\n\
         r1 = { module = \"std.mix\" }\n\
         r2 = { module = \"std.mix\" }\n\
         r = { module = \"std.add\" }\n\
         out = { module = \"std.audio_out\" }\n",
        "  { from = \"clk.wrap\", to = \"fast.reset\" },\n\
         \x20 { from = \"clk.wrap\", to = \"cnt.trigger\" },\n\
         \x20 { from = \"clk.wrap\", to = \"integ.reset\" },\n\
         \x20 { from = \"clk.wrap\", to = \"rnd.trigger\" },\n\
         \x20 { from = \"fast.wrap\", to = \"cd.in\" },\n\
         \x20 { from = \"cd.out\", to = \"rnd2.trigger\" },\n\
         \x20 { from = \"fast.phase\", to = \"integ.in\", scale = 2 },\n\
         \x20 { from = \"n.lo\", to = \"buf.index\" },\n\
         \x20 { from = \"fast.phase\", to = \"buf.value\" },\n\
         \x20 { from = \"on.out\", to = \"buf.gate\" },\n\
         \x20 { from = \"slow.phase\", to = \"buf.read0\", scale = 64 },\n\
         \x20 { from = \"n.lo\", to = \"buf.read1\" },\n\
         \x20 { from = \"fast.phase\", to = \"tab.pos\", scale = 4 },\n\
         \x20 { from = \"integ.out\", to = \"te.in\" },\n\
         \x20 { from = \"clk.wrap\", to = \"te.trigger\" },\n\
         \x20 { from = \"fast.phase\", to = \"te2.in\" },\n\
         \x20 { from = \"clk.wrap\", to = \"te2.trigger\" },\n\
         \x20 { from = \"te.out\", to = \"lm.a\" },\n\
         \x20 { from = \"te2.out\", to = \"lm.b\" },\n\
         \x20 { from = \"lm.out\", to = \"lat.in\" },\n\
         \x20 { from = \"te.out\", to = \"rt.in\" },\n\
         \x20 { from = \"rnd.out\", to = \"rt.gate\" },\n\
         \x20 { from = \"rt.a\", to = \"la.in\" },\n\
         \x20 { from = \"rt.b\", to = \"lb.in\" },\n\
         \x20 { from = \"fast.phase\", to = \"pk.e0\" },\n\
         \x20 { from = \"integ.out\", to = \"pk.e1\" },\n\
         \x20 { from = \"rnd.out\", to = \"pk.e2\" },\n\
         \x20 { from = \"cnt.count\", to = \"pk.e3\" },\n\
         \x20 { from = \"pk.out\", to = \"vs.a\" },\n\
         \x20 { from = \"pk.out\", to = \"vs.b\" },\n\
         \x20 { from = \"pk.out\", to = \"vm.a\" },\n\
         \x20 { from = \"vs.out\", to = \"vm.b\" },\n\
         \x20 { from = \"vm.out\", to = \"red.in\" },\n\
         \x20 { from = \"vs.out\", to = \"ix.in\" },\n\
         \x20 { from = \"fast.phase\", to = \"ix.pos\", scale = 3 },\n\
         \x20 { from = \"vm.out\", to = \"up.in\" },\n\
         \x20 { from = \"buf.out0\", to = \"l1.a\", scale = 0.1 },\n\
         \x20 { from = \"buf.out1\", to = \"l1.b\", scale = 0.1 },\n\
         \x20 { from = \"tab.out\", to = \"l1.c\", scale = 0.1 },\n\
         \x20 { from = \"lat.out\", to = \"l1.d\", scale = 0.1 },\n\
         \x20 { from = \"la.out\", to = \"l2.a\", scale = 0.05 },\n\
         \x20 { from = \"red.sum\", to = \"l2.b\", scale = 0.01 },\n\
         \x20 { from = \"ix.out\", to = \"l2.c\", scale = 0.05 },\n\
         \x20 { from = \"up.e3\", to = \"l2.d\", scale = 0.01 },\n\
         \x20 { from = \"integ.out\", to = \"r1.a\", scale = 0.1 },\n\
         \x20 { from = \"rnd.out\", to = \"r1.b\", scale = 0.1 },\n\
         \x20 { from = \"rnd2.out\", to = \"r1.c\", scale = 0.1 },\n\
         \x20 { from = \"lb.out\", to = \"r1.d\", scale = 0.05 },\n\
         \x20 { from = \"red.mean\", to = \"r2.a\", scale = 0.05 },\n\
         \x20 { from = \"red.min\", to = \"r2.b\", scale = 0.05 },\n\
         \x20 { from = \"red.max\", to = \"r2.c\", scale = 0.05 },\n\
         \x20 { from = \"cnt.count\", to = \"r2.d\", scale = 0.01 },\n\
         \x20 { from = \"l1.out\", to = \"l.a\" },\n\
         \x20 { from = \"l2.out\", to = \"l.b\" },\n\
         \x20 { from = \"l.out\", to = \"out.l\" },\n\
         \x20 { from = \"r1.out\", to = \"r.a\" },\n\
         \x20 { from = \"r2.out\", to = \"r.b\" },\n\
         \x20 { from = \"r.out\", to = \"out.r\" },\n",
    );
    let plan = project.plan(&registry()).unwrap().plan;
    let events = [
        (37, "/rnd.hi", 2.0),
        (1_000, "/cnt.step", -1.0),
        (1_001, "/buf.size", 8.0),
        (2_500, "/fast.freq", 500.0),
    ];
    let run = |partition, threads| {
        let mut pushed = false;
        render(&plan, (8_000, 5, 4_000), partition, threads, |engine| {
            if !pushed {
                pushed = true;
                for (n, &(frame, target, value)) in events.iter().enumerate() {
                    engine
                        .push_external(ExternalEvent {
                            frame: Frame(frame),
                            sequence: n as u64,
                            target: target.parse().unwrap(),
                            payload: EventPayload::Set(value),
                        })
                        .unwrap();
                }
            }
            Ok(None)
        })
    };
    let reference = run(Partition::PerFrame, 1);
    assert_eq!(reference.channels, 2);
    for channel in 0..2 {
        let samples: Vec<f64> = reference
            .samples
            .iter()
            .skip(channel)
            .step_by(2)
            .copied()
            .collect();
        assert!(
            samples.iter().any(|&x| x != samples[0]),
            "channel {channel}"
        );
    }
    let reference = hashes(&reference);
    let runs = partitions().map(|p| (p, 1)).chain(thread_grid());
    for (partition, threads) in runs {
        assert_eq!(
            hashes(&run(partition, threads)),
            reference,
            "{partition:?}, {threads} threads"
        );
    }
    assert_no_violation();
}
