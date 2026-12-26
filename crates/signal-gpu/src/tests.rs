use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use super::channel::Channel;
use super::service::GpuService;
use super::{Failure, GpuError, KernelSpec, Outcome};

/// `output[i] = 2 · input[i] + 1`, for 64 words.
const DOUBLE: KernelSpec = KernelSpec {
    wgsl: "@group(0) @binding(0) var<storage, read> input: array<f32>;
@group(0) @binding(1) var<storage, read_write> output: array<f32>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    output[id.x] = 2.0 * input[id.x] + 1.0;
}",
    entry: "main",
    input_words: 64,
    output_words: 64,
    workgroups: (1, 1, 1),
};

/// A private noop service (the GPU's own values are checked by the
/// adapter tests in `tests/service.rs`, on a GPU).
fn service() -> GpuService {
    GpuService::start_noop().unwrap()
}

fn wait_done(channel: &Channel) -> u64 {
    let start = Instant::now();
    loop {
        if let Some(seq) = channel.peek_done() {
            return seq;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no result");
        thread::yield_now();
    }
}

/// Jobs round-trip through the GPU thread in submission order (with the
/// kernel's result on a GPU; the noop device computes nothing); a full
/// pool refuses without allocating; a taken job goes back to the pool.
#[test]
fn jobs_run_in_order_on_the_gpu_thread() {
    let service = service();
    let mut channel = service.channel(DOUBLE, 2).unwrap();
    assert!(channel.submit(7, |input| {
        for (i, x) in input.iter_mut().enumerate() {
            *x = i as f32;
        }
    }));
    assert!(channel.submit(8, |input| input.fill(-1.0)));
    assert!(!channel.submit(9, |_| {}), "both jobs are in flight");
    for (seq, expect) in [(7, None), (8, Some(-1.0))] {
        assert_eq!(wait_done(&channel), seq);
        let job = channel.take_done().unwrap();
        assert_eq!(job.seq(), seq);
        assert!(!job.failed());
        if !service.is_noop() {
            for (i, &y) in job.output().iter().enumerate() {
                let x = expect.unwrap_or(i as f32);
                assert_eq!(y, 2.0 * x + 1.0);
            }
        }
        channel.recycle(job).unwrap();
    }
    assert!(channel.submit(9, |input| input.fill(0.0)));
    assert_eq!(wait_done(&channel), 9);
    assert!(service.jobs_run() >= 3);
    assert!(!channel.is_lost());
}

/// A kernel that does not compile is refused on the control side.
#[test]
fn a_bad_kernel_is_refused() {
    let service = service();
    let bad = KernelSpec {
        wgsl: "this is not wgsl",
        ..DOUBLE
    };
    assert!(matches!(service.channel(bad, 1), Err(GpuError::Kernel(_))));
    let empty = KernelSpec {
        input_words: 0,
        ..DOUBLE
    };
    assert!(matches!(
        service.channel(empty, 1),
        Err(GpuError::Kernel(_))
    ));
}

/// The test hook holds finished jobs back; a stopped service loses the
/// jobs in flight, and its channels say so instead of waiting forever.
#[test]
fn the_completion_delay_holds_results_and_a_stopped_service_is_lost() {
    let service = service();
    let mut channel = service.channel(DOUBLE, 2).unwrap();
    service.set_completion_delay(Duration::from_millis(300));
    let start = Instant::now();
    assert!(channel.submit(1, |_| {}));
    assert_eq!(wait_done(&channel), 1);
    assert!(start.elapsed() >= Duration::from_millis(300));
    service.set_completion_delay(Duration::from_secs(60));
    let job = channel.take_done().unwrap();
    channel.recycle(job).unwrap();
    assert!(channel.submit(2, |_| {}));
    thread::sleep(Duration::from_millis(50));
    assert_eq!(channel.peek_done(), None, "held back");
    assert!(!channel.is_lost());
    drop(service);
    assert!(channel.is_lost(), "the GPU thread ended with job 2 held");
}

/// An error no scope captured, raised while a job is in flight, is that
/// job's: it ends `Failed(Uncaptured)`, not `Ok`.
#[test]
fn an_uncaptured_error_fails_the_job_in_flight() {
    let service = GpuService::start_noop().unwrap();
    let mut channel = service.channel(DOUBLE, 1).unwrap();
    channel.set_execution_delay(Duration::from_millis(200));
    assert!(channel.submit(1, |_| {}));
    thread::sleep(Duration::from_millis(50));
    // As the device's handler does, for an error raised outside a scope.
    service.shared.uncaptured.fetch_add(1, Ordering::AcqRel);
    wait_done(&channel);
    let job = channel.take_done().unwrap();
    assert_eq!(job.outcome(), Outcome::Failed(Failure::Uncaptured));
    channel.recycle(job).unwrap();
    channel.set_execution_delay(Duration::ZERO);
    assert!(channel.submit(2, |_| {}));
    wait_done(&channel);
    assert_eq!(channel.take_done().unwrap().outcome(), Outcome::Ok);
}
