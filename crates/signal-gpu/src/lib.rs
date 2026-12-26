//! Signal's GPU device service (ADR 0019 §3).
//!
//! A [`GpuService`] owns one wgpu adapter and device (Metal backend), created
//! on the control side, and one dedicated thread, `signal-gpu-<id>`, which is
//! the only thread that submits work to that device or polls it. A GPU-backed module
//! talks to it through a [`Channel`]: a fixed set of [`Job`] buffers moved
//! between the module and the GPU thread through two lock-free `rtrb` SPSC
//! queues (submit, done), whose atomic indices are the completion signal.
//! Submitting, polling and recycling never block, lock or allocate, so they
//! may run on the audio thread or the real-time workers; the GPU work itself
//! stays on the GPU thread (and, offline, whoever the engine waits on: never
//! in real time).
//!
//! M2.7-5: a channel that cannot run is refused when it is made
//! ([`GpuService::channel`]); every job ends with an explicit [`Outcome`];
//! a job belongs to its channel ([`Channel::recycle`]); jobs complete
//! asynchronously, at most [`MAX_IN_FLIGHT`] at a time, so a slow job holds
//! back no other channel; and the service is `running → draining → stopped`,
//! or `lost` from any state ([`ServiceState`]), with a bounded
//! [`shutdown`](GpuService::shutdown).
//!
//! M2.7-2: every adapter of the machine is a device ([`inventory`]). A
//! [`DevicePool`] owns one service per device (there is no process-wide
//! service), replaces a lost one with a new generation, and lends GPU-backed
//! instances their device by a deterministic placement ([`GpuHost`]); a
//! module's [`PlacedChannel`] takes the replacement without blocking. Large
//! work may be split across devices only through a fixed split and combine
//! order ([`SplitChannel`]).
//!
//! A machine without a usable adapter has an empty pool: GPU-backed modules
//! then have no channel and the engine reports their due results as lost.
//! The GPU path is always optional; the CPU stays the deterministic default.

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, PoisonError};

mod inventory;
mod placement;
mod pool;
mod split;

pub use inventory::{AdapterInfo, AdapterLimits, Inventory, inventory};
pub use placement::{GpuHost, Placed};
pub use pool::{DevicePool, Lease, PlacedChannel, Selection, SlotStatus};
pub use split::SplitChannel;
use std::time::Duration;

mod channel;
mod service;
#[cfg(test)]
mod tests;
mod worker;

pub use channel::{Channel, ChannelId, Job};
pub use service::GpuService;

/// How long the GPU thread sleeps when nothing progressed (it never parks,
/// so a submitting thread never has to wake it: no system call on the audio
/// side).
pub const IDLE_SLEEP: Duration = Duration::from_micros(50);

/// How long it sleeps while no module has a channel (a new channel waits at
/// most this long to be served, well within a block).
pub const UNUSED_SLEEP: Duration = Duration::from_millis(1);

/// The most jobs in flight on the device at once (one per channel at a time).
pub const MAX_IN_FLIGHT: usize = 16;

/// How long a [`shutdown`](GpuService::shutdown) lets the jobs in flight and
/// the held results finish before the GPU thread ends without them.
pub const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);

/// How much longer than [`SHUTDOWN_TIMEOUT`] the control side waits for the
/// GPU thread to end before it stops waiting and reports (never joining a
/// thread that has not ended).
pub const JOIN_MARGIN: Duration = Duration::from_millis(250);

/// A compute kernel: WGSL with one entry point that reads
/// `@group(0) @binding(0) var<storage, read> input: array<f32>` and writes
/// `@group(0) @binding(1) var<storage, read_write> output: array<f32>`, and
/// uses no other resource.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KernelSpec {
    /// The shader source; with `entry`, the key its pipeline is cached by
    /// (by content).
    pub wgsl: &'static str,
    /// The entry point.
    pub entry: &'static str,
    /// The `f32` words of a job's input.
    pub input_words: usize,
    /// The `f32` words of a job's output.
    pub output_words: usize,
    /// The workgroups dispatched per job (x, y, z): the channel's own.
    pub workgroups: (u32, u32, u32),
}

/// Why the service or a channel could not be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GpuError {
    /// No Metal adapter, or the device could not be created.
    NoDevice(String),
    /// The kernel did not compile, its bindings are not the channel's, or
    /// its sizes are 0.
    Kernel(String),
    /// The channel cannot run on this device: its workgroups or buffers
    /// exceed the device's limits, or its buffers are smaller than the
    /// shader needs.
    Invalid(String),
    /// The service is draining, stopped or lost.
    Stopped,
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GpuError::NoDevice(why) => write!(f, "no usable GPU device: {why}"),
            GpuError::Kernel(why) => write!(f, "GPU kernel: {why}"),
            GpuError::Invalid(why) => write!(f, "GPU channel cannot run: {why}"),
            GpuError::Stopped => write!(f, "the GPU service is not running"),
        }
    }
}

impl std::error::Error for GpuError {}

/// Why a job did not produce a result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// A validation error around its submission.
    Validation,
    /// The device ran out of memory.
    OutOfMemory,
    /// An internal error of the device or driver.
    Internal,
    /// Its result could not be mapped for reading.
    Mapping,
    /// An error no scope captured was raised while it was in flight.
    Uncaptured,
    /// It was not run: the service was shutting down.
    Stopped,
}

/// How a job ended. Only `Ok` carries a result; otherwise its output is 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It ran and its result was read.
    Ok,
    /// It did not run correctly.
    Failed(Failure),
    /// The device was lost (reported once the device-lost callback, or the
    /// test hook, has run; a job just before may end `Failed`).
    DeviceLost,
}

/// The state of a [`GpuService`]: `Running → Draining → Stopped`, and
/// `Lost` from any state, for good.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceState {
    /// Jobs are accepted and run.
    Running,
    /// Shutting down: no job is started; jobs in flight finish.
    Draining,
    /// The GPU thread has ended.
    Stopped,
    /// The device was lost: every job ends [`Outcome::DeviceLost`].
    Lost,
}

const RUNNING: u8 = 0;

const DRAINING: u8 = 1;

const STOPPED: u8 = 2;

const LOST: u8 = 3;

/// Test hook (M2.7-5): a real wgpu error for the next job started.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Injected {
    /// Its dispatch exceeds the device's limit (a validation error).
    Dispatch,
    /// Its result is mapped from an unaligned offset (a mapping error).
    Map,
}

const INJECT_DISPATCH: u8 = 1;

const INJECT_MAP: u8 = 2;

/// Jobs that ended other than `Ok`, by reason, since the start, and the
/// last device error's message. Diagnostics for the control side: each
/// job carries its own [`Outcome`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FaultCounts {
    /// `Failed(Validation)`.
    pub validation: u64,
    /// `Failed(OutOfMemory)`.
    pub out_of_memory: u64,
    /// `Failed(Internal)`.
    pub internal: u64,
    /// `Failed(Mapping)`.
    pub mapping: u64,
    /// `Failed(Uncaptured)`.
    pub uncaptured: u64,
    /// `Failed(Stopped)`.
    pub stopped: u64,
    /// `DeviceLost`.
    pub device_lost: u64,
    /// Errors no scope captured (each also fails the jobs then in flight).
    pub uncaptured_errors: u64,
    /// The last device error or loss, as wgpu described it.
    pub last_error: Option<String>,
}

/// What a [`shutdown`](GpuService::shutdown) did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShutdownReport {
    /// The state afterwards: `Stopped`, or `Lost`.
    pub final_state: ServiceState,
    /// How long it took.
    pub elapsed: Duration,
    /// Jobs in flight or held when the GPU thread ended (they never came
    /// back; their channels report [`is_lost`](Channel::is_lost)).
    pub abandoned_jobs: u64,
    /// The GPU thread did not end within [`SHUTDOWN_TIMEOUT`] +
    /// [`JOIN_MARGIN`]: it was left running, not joined.
    pub timed_out: bool,
}

impl fmt::Display for ShutdownReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "shutdown {:?} in {:?}, {} job(s) abandoned{}",
            self.final_state,
            self.elapsed,
            self.abandoned_jobs,
            if self.timed_out {
                ", the GPU thread did not end in time and was not joined"
            } else {
                ""
            }
        )
    }
}

/// What the control side and the GPU thread share.
#[derive(Debug, Default)]
struct Shared {
    state: AtomicU8,
    /// A shutdown was asked for.
    stop: AtomicBool,
    /// Test hook: finished jobs are published this many µs late.
    delay_us: AtomicU64,
    /// Jobs started on the device since the start.
    jobs: AtomicU64,
    /// Errors no scope captured.
    uncaptured: AtomicU64,
    /// Test hook: an [`Injected`] error for the next job.
    inject: AtomicU8,
    /// The most jobs in flight at once.
    peak_in_flight: AtomicUsize,
    /// Jobs the GPU thread ended without.
    abandoned: AtomicU64,
    /// Counts of [`FaultCounts`], in its field order.
    faults: [AtomicU64; 7],
    last_error: Mutex<Option<String>>,
    /// The pool's watcher, woken when the device is lost (M2.7-2). Never
    /// used on a real-time thread: a loss is recorded by wgpu's device-lost
    /// callback or the test hook.
    wake: Option<Mutex<Sender<()>>>,
}

impl Shared {
    fn state(&self) -> ServiceState {
        match self.state.load(Ordering::Acquire) {
            RUNNING => ServiceState::Running,
            DRAINING => ServiceState::Draining,
            STOPPED => ServiceState::Stopped,
            _ => ServiceState::Lost,
        }
    }

    fn is_lost(&self) -> bool {
        self.state.load(Ordering::Acquire) == LOST
    }

    /// `from → to`, unless the state is another (in particular `Lost`).
    fn advance(&self, from: u8, to: u8) {
        let _ = self
            .state
            .compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire);
    }

    fn lose(&self, why: String) {
        self.state.store(LOST, Ordering::Release);
        self.note(why);
        if let Some(wake) = &self.wake {
            let _ = wake.lock().unwrap_or_else(PoisonError::into_inner).send(());
        }
    }

    /// Off the real-time threads only (it locks).
    fn note(&self, why: String) {
        *self
            .last_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(why);
    }

    fn count(&self, outcome: Outcome) {
        let at = match outcome {
            Outcome::Ok => return,
            Outcome::Failed(Failure::Validation) => 0,
            Outcome::Failed(Failure::OutOfMemory) => 1,
            Outcome::Failed(Failure::Internal) => 2,
            Outcome::Failed(Failure::Mapping) => 3,
            Outcome::Failed(Failure::Uncaptured) => 4,
            Outcome::Failed(Failure::Stopped) => 5,
            Outcome::DeviceLost => 6,
        };
        if let Some(n) = self.faults.get(at) {
            n.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// A compiled kernel: the pipeline only, shared by every channel of the
/// same shader and entry point.
struct Kernel {
    pipeline: wgpu::ComputePipeline,
}

/// The cache key: the shader's text (compared by content) and entry point.
type KernelKey = (&'static str, &'static str);

/// The adapter a service runs on, as its backend describes it: what a
/// session records of a device it used (M2.7-8,
/// `docs/session-format.md` §2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterIdentity {
    /// The backend (`Metal`; `Noop` for the test device).
    pub backend: String,
    /// The adapter's name.
    pub name: String,
    /// Its PCI vendor id (0 where the backend has none).
    pub vendor: u32,
    /// Its PCI device id (0 where the backend has none).
    pub device_id: u32,
    /// The driver's name.
    pub driver: String,
    /// The driver's version or other information.
    pub driver_info: String,
}
