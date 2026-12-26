//! The GPU partials' table.

use std::time::Instant;

use serde_json::{Value, json};

use super::measure::timing_of;
use super::{GPU_GIVE_UP, MIN_REPEATS, SAMPLE_RATE, Timing, budget_ns};

/// The GPU partial bank's figures, in ns per block of the bank.
pub(super) struct GpuBench {
    /// [`reference`](signal_lab::gpu_partials::reference): the block on the CPU.
    cpu: Timing,
    /// What the module does on the audio thread per block: the phases and
    /// the job's input, and the submission.
    audio_side: Timing,
    /// Each GPU device's round trip (M2.7-2), in the pool's order (by id).
    devices: Vec<DeviceBench>,
    /// Why there is no device, when there is none.
    no_gpu: Option<String>,
}

/// One GPU device's figures.
pub(super) struct DeviceBench {
    /// Its stable id.
    id: String,
    /// Its name and backend.
    adapter: String,
    /// From submission to the result in hand, on the calling thread; or why
    /// it was not measured (its channel failed).
    round_trip: Result<Timing, String>,
}

impl GpuBench {
    pub(super) fn json(&self) -> Value {
        use signal_lab::gpu_partials::{BLOCK_FRAMES, LATENCY_BLOCKS, PARTIALS};
        let block_ns = BLOCK_FRAMES as f64 * budget_ns();
        let devices: Vec<Value> = self
            .devices
            .iter()
            .map(|d| {
                json!({
                    "id": d.id,
                    "adapter": d.adapter,
                    "no_gpu": d.round_trip.as_ref().err(),
                    "per_block": {
                        "gpu_round_trip": d.round_trip.as_ref().ok().map(Timing::json),
                    },
                })
            })
            .collect();
        json!({
            "partials": PARTIALS,
            "block_frames": BLOCK_FRAMES,
            "latency_blocks": LATENCY_BLOCKS,
            "block_ns": block_ns,
            "no_gpu": self.no_gpu,
            "devices": devices,
            "per_block": {
                "cpu_reference": self.cpu.json(),
                "audio_side": self.audio_side.json(),
            },
        })
    }

    pub(super) fn text(&self) -> String {
        use signal_lab::gpu_partials::{BLOCK_FRAMES, LATENCY_BLOCKS, PARTIALS};
        let block_ns = BLOCK_FRAMES as f64 * budget_ns();
        let row = |name: &str, t: &Timing| {
            format!(
                "\n  {name:<24} {:>12.0} {:>12.0}  {:>6.1} % of a block",
                t.median,
                t.p99,
                100.0 * t.median / block_ns
            )
        };
        let mut text = format!(
            "GPU partial bank (lab.gpu_partials: {PARTIALS} partials, {BLOCK_FRAMES}-frame blocks \
             of {block_ns:.0} ns, {LATENCY_BLOCKS} blocks late; median, p99 ns per block):"
        );
        if let Some(why) = &self.no_gpu {
            text.push_str(&format!("\n  GPU round trip not measured: {why}"));
        }
        for device in &self.devices {
            text.push_str(&format!("\n  device {} ({})", device.id, device.adapter));
            match &device.round_trip {
                Ok(round_trip) => text.push_str(&row("  GPU round trip", round_trip)),
                Err(why) => text.push_str(&format!("\n    GPU round trip not measured: {why}")),
            }
        }
        text.push_str(&row("CPU reference", &self.cpu));
        text.push_str(&row("audio side (submit)", &self.audio_side));
        text
    }
}

/// Times the GPU partial bank for about `seconds` per row: the CPU
/// reference of a block, the module's audio-side work per block, and on each
/// GPU device the Setup allows (M2.7-2) the round trip (submit, compute on
/// its `signal-gpu-<id>` thread, result back), one block at a time, with the
/// parameters changing every block.
pub(super) fn gpu_partials(seconds: f64, json: bool, setup: Option<&std::path::Path>) -> GpuBench {
    use std::sync::Arc;

    use signal_gpu::DevicePool;
    use signal_lab::gpu_partials::{BLOCK_FRAMES, Bank, KERNEL, Params, pack, reference};

    let params = |n: usize| Params {
        freq: 55.0 * (1.0 + 0.01 * (n % 7) as f64),
        ..Params::default()
    };
    let time = |mut block: Box<dyn FnMut(usize) + '_>| {
        let mut repeats = Vec::new();
        let start = Instant::now();
        while repeats.len() < MIN_REPEATS || start.elapsed().as_secs_f64() < seconds {
            let began = Instant::now();
            block(repeats.len());
            repeats.push(began.elapsed().as_nanos() as f64);
        }
        timing_of(repeats)
    };
    let rate = f64::from(SAMPLE_RATE);
    let mut bank = Bank::new(rate);
    let mut out = vec![0.0; BLOCK_FRAMES];
    let cpu = time(Box::new(|n| {
        reference(bank.next_block(params(n)), &mut out)
    }));
    let mut input = vec![0.0f32; KERNEL.input_words];
    let audio_side = time(Box::new(|n| pack(bank.next_block(params(n)), &mut input)));
    let (selection, narrowed, problems) = crate::gpu::setup::selection(setup);
    for problem in &problems {
        eprintln!("signal: bench: {problem}");
    }
    if let Some((path, devices)) = &narrowed {
        eprintln!(
            "signal: bench: GPU devices limited by the Setup {path}: gpu_devices = {devices}"
        );
    }
    let pool = Arc::new(DevicePool::open(&selection));
    let no_gpu = pool.devices().is_empty().then(|| {
        let mut why = signal_gpu::inventory()
            .error
            .unwrap_or_else(|| "the Setup's gpu_devices allows no GPU adapter".to_owned());
        for report in pool.reports() {
            why.push_str(&format!("; {report}"));
        }
        why
    });
    let mut devices = Vec::new();
    for info in pool.devices() {
        let channel = DevicePool::lease(&pool, info.index)
            .channel(KERNEL, 1)
            .map_err(|e| e.to_string());
        let mut bank = Bank::new(rate);
        let round_trip = channel.map(|mut channel| {
            time(Box::new(move |n| {
                let block = bank.next_block(params(n));
                if channel.submit(n as u64, |input| pack(block, input)) {
                    let began = Instant::now();
                    while channel.peek_done().is_none() && began.elapsed() < GPU_GIVE_UP {
                        std::hint::spin_loop();
                    }
                    if let Some(job) = channel.take_done() {
                        // Its own job; not real time, so a refused one may drop.
                        let _ = channel.recycle(job);
                    }
                }
            }))
        });
        if !json {
            eprintln!(
                "signal: bench: GPU partial bank on {}: {} per block",
                info.id,
                round_trip
                    .as_ref()
                    .map_or("not measured".to_owned(), |t| format!("{:.0} ns", t.median))
            );
        }
        devices.push(DeviceBench {
            id: info.id.clone(),
            adapter: format!("{} ({})", info.name, info.backend),
            round_trip,
        });
    }
    if !json {
        eprintln!(
            "signal: bench: GPU partial bank: CPU {:.0} ns per block, {} GPU device(s)",
            cpu.median,
            devices.len()
        );
    }
    GpuBench {
        cpu,
        audio_side,
        devices,
        no_gpu,
    }
}
