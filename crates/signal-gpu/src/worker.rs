//! The service's thread: jobs started, awaited and completed.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use super::channel::{Job, Probe};
use super::{
    Failure, IDLE_SLEEP, INJECT_DISPATCH, INJECT_MAP, Kernel, MAX_IN_FLIGHT, Outcome,
    SHUTDOWN_TIMEOUT, Shared, UNUSED_SLEEP,
};

/// A lane's staging map: none asked, asked, and its callback's answer.
pub(super) const MAP_NONE: u8 = 0;

const MAP_PENDING: u8 = 1;

const MAP_OK: u8 = 2;

const MAP_ERR: u8 = 3;

/// A job on the device.
pub(super) struct Flight {
    pub(super) job: Job,
    /// An error of its submission.
    failure: Option<Failure>,
    /// Its `map_async` was refused in its scope.
    map_refused: bool,
    /// The uncaptured-error count when it started.
    pub(super) uncaptured: u64,
    /// Not complete before (the execution delay test hook).
    ready_at: Instant,
}

/// The GPU thread's end of a channel.
pub(super) struct Lane {
    pub(super) jobs: rtrb::Consumer<Job>,
    pub(super) done: rtrb::Producer<Job>,
    /// Finished jobs and when they may be published (the test hook).
    pub(super) held: VecDeque<(Instant, Job)>,
    pub(super) kernel: Arc<Kernel>,
    pub(super) workgroups: (u32, u32, u32),
    pub(super) bind_group: wgpu::BindGroup,
    pub(super) input: wgpu::Buffer,
    pub(super) output: wgpu::Buffer,
    /// The input as bytes, for the upload.
    pub(super) bytes: Vec<u8>,
    pub(super) staging: wgpu::Buffer,
    pub(super) probe: Arc<Probe>,
    /// The staging map's state (`MAP_*`), written by its callback.
    pub(super) mapped: Arc<AtomicU8>,
    /// Its job on the device: at most one at a time.
    pub(super) flight: Option<Flight>,
}

/// The GPU thread: starts at most one job per channel and at most
/// [`MAX_IN_FLIGHT`] in all, in turn, polls the device without blocking,
/// completes each job whose result is mapped, and publishes it (after the
/// test hook's delay). A slow job holds back only its own channel.
pub(super) fn gpu_thread(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    shared: &Shared,
    new: &Receiver<Lane>,
) {
    let mut lanes: Vec<Lane> = Vec::new();
    let mut next = 0usize;
    let mut deadline = None;
    loop {
        let stopping = shared.stop.load(Ordering::Acquire);
        if stopping && deadline.is_none() {
            deadline = Some(Instant::now() + SHUTDOWN_TIMEOUT);
        }
        let mut gone = false;
        loop {
            match new.try_recv() {
                Ok(lane) => lanes.push(lane),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    gone = true;
                    break;
                }
            }
        }
        let now = Instant::now();
        let delay = Duration::from_micros(shared.delay_us.load(Ordering::Relaxed));
        let mut busy = false;
        if !shared.is_lost() {
            let _ = device.poll(wgpu::PollType::Poll);
        }
        // Complete what is done; jobs never started while stopping come
        // back as such.
        for lane in &mut lanes {
            if lane
                .flight
                .as_ref()
                .is_some_and(|f| ready(shared, lane, f, now))
                && let Some(flight) = lane.flight.take()
            {
                busy = true;
                let job = complete(device, shared, lane, flight);
                lane.held.push_back((now + delay, job));
            }
            if stopping {
                while let Ok(mut job) = lane.jobs.pop() {
                    job.outcome = Outcome::Failed(Failure::Stopped);
                    job.output.fill(0.0);
                    lane.held.push_back((now, job));
                }
            }
        }
        // Start one job on each idle channel, in turn, within the bound.
        let mut in_flight = lanes.iter().filter(|l| l.flight.is_some()).count();
        if !stopping && !lanes.is_empty() {
            let count = lanes.len();
            for k in 0..count {
                if in_flight >= MAX_IN_FLIGHT {
                    break;
                }
                let Some(lane) = lanes.get_mut((next + k) % count) else {
                    continue;
                };
                if lane.flight.is_some() || lane.jobs.is_abandoned() {
                    continue;
                }
                if let Ok(job) = lane.jobs.pop() {
                    busy = true;
                    let flight = start(device, queue, shared, lane, job, now);
                    lane.flight = Some(flight);
                    in_flight += 1;
                }
            }
            next = (next + 1) % count;
            shared.peak_in_flight.fetch_max(in_flight, Ordering::AcqRel);
        }
        // Publish what is due; a lost device's jobs are all lost.
        let lost = shared.is_lost();
        for lane in &mut lanes {
            while lane.held.front().is_some_and(|(at, _)| *at <= now) {
                let Some((at, mut job)) = lane.held.pop_front() else {
                    break;
                };
                // Loss takes precedence over every other outcome, shutdown's too.
                if lost {
                    job.outcome = Outcome::DeviceLost;
                    job.output.fill(0.0);
                }
                let outcome = job.outcome;
                // The done queue holds every job of the channel: never full.
                if let Err(rtrb::PushError::Full(job)) = lane.done.push(job) {
                    lane.held.push_front((at, job));
                    break;
                }
                shared.count(outcome);
            }
        }
        // A dropped channel: its jobs are dropped here, not on the audio
        // thread, once none is on the device.
        lanes.retain(|lane| !lane.jobs.is_abandoned() || lane.flight.is_some());
        let pending = lanes
            .iter()
            .any(|l| l.flight.is_some() || !l.held.is_empty());
        if stopping && (!pending || deadline.is_some_and(|d| now >= d)) {
            let left = lanes
                .iter()
                .map(|l| l.held.len() as u64 + u64::from(l.flight.is_some()))
                .sum();
            shared.abandoned.store(left, Ordering::Release);
            return;
        }
        // The service is gone without a shutdown; finish what is pending.
        if gone && lanes.is_empty() {
            return;
        }
        if lanes.is_empty() {
            thread::sleep(UNUSED_SLEEP);
        } else if !busy {
            thread::sleep(IDLE_SLEEP);
        }
    }
}

/// Whether `flight` can be completed: its map's callback has answered (the
/// staging buffer is never unmapped while its map is pending) and its test
/// delay has passed; on a lost device at once (no device call is made).
pub(super) fn ready(shared: &Shared, lane: &Lane, flight: &Flight, now: Instant) -> bool {
    if shared.is_lost() {
        return true;
    }
    let answered = matches!(lane.mapped.load(Ordering::Acquire), MAP_OK | MAP_ERR);
    answered && now >= flight.ready_at
}

/// Starts `job` on the device: upload, dispatch, copy and map, each inside
/// error scopes, so its errors are its own.
pub(super) fn start(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    shared: &Shared,
    lane: &mut Lane,
    job: Job,
    now: Instant,
) -> Flight {
    let ready_at = now + Duration::from_micros(lane.probe.delay_us.load(Ordering::Relaxed));
    let uncaptured = shared.uncaptured.load(Ordering::Acquire);
    let mut flight = Flight {
        job,
        failure: None,
        map_refused: false,
        uncaptured,
        ready_at,
    };
    if shared.is_lost() {
        return flight;
    }
    shared.jobs.fetch_add(1, Ordering::Relaxed);
    let inject = shared.inject.swap(0, Ordering::AcqRel);
    let (x, y, z) = if inject == INJECT_DISPATCH {
        (
            device.limits().max_compute_workgroups_per_dimension + 1,
            1,
            1,
        )
    } else {
        lane.workgroups
    };
    for (bytes, x) in lane
        .bytes
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(flight.job.input.iter())
    {
        bytes.copy_from_slice(&x.to_ne_bytes());
    }
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    queue.write_buffer(&lane.input, 0, &lane.bytes);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(&lane.kernel.pipeline);
        pass.set_bind_group(0, &lane.bind_group, &[]);
        pass.dispatch_workgroups(x, y, z);
    }
    encoder.copy_buffer_to_buffer(&lane.output, 0, &lane.staging, 0, None);
    queue.submit([encoder.finish()]);
    let [dx, dy, dz] = &lane.probe.dispatched;
    dx.store(x, Ordering::Release);
    dy.store(y, Ordering::Release);
    dz.store(z, Ordering::Release);
    let internal = pollster::block_on(internal.pop());
    let memory = pollster::block_on(memory.pop());
    let validation = pollster::block_on(validation.pop());
    flight.failure = if let Some(e) = validation {
        shared.note(e.to_string());
        Some(Failure::Validation)
    } else if let Some(e) = memory {
        shared.note(e.to_string());
        Some(Failure::OutOfMemory)
    } else if let Some(e) = internal {
        shared.note(e.to_string());
        Some(Failure::Internal)
    } else {
        None
    };
    // The map: its result is the callback's, never the buffer's contents.
    lane.mapped.store(MAP_PENDING, Ordering::Release);
    let state = Arc::clone(&lane.mapped);
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let slice = if inject == INJECT_MAP {
        lane.staging.slice(4..)
    } else {
        lane.staging.slice(..)
    };
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let answer = if result.is_ok() { MAP_OK } else { MAP_ERR };
        state.store(answer, Ordering::Release);
    });
    if let Some(e) = pollster::block_on(scope.pop()) {
        shared.note(e.to_string());
        flight.map_refused = true;
    }
    flight
}

/// Ends `flight` with its outcome: lost, a submission error, a mapping
/// error, an uncaptured error while it was in flight, or else `Ok` with its
/// result read. The staging buffer is unmapped after every map, answered
/// `Ok` or not, in scopes of its own, so the next map can succeed and no
/// error of this job reaches the next.
fn complete(device: &wgpu::Device, shared: &Shared, lane: &mut Lane, flight: Flight) -> Job {
    let Flight {
        mut job,
        failure,
        map_refused,
        uncaptured,
        ..
    } = flight;
    if shared.is_lost() {
        job.outcome = Outcome::DeviceLost;
        job.output.fill(0.0);
        return job;
    }
    let mapped = lane.mapped.swap(MAP_NONE, Ordering::AcqRel);
    job.outcome = if let Some(failure) = failure {
        Outcome::Failed(failure)
    } else if map_refused || mapped != MAP_OK {
        Outcome::Failed(Failure::Mapping)
    } else if shared.uncaptured.load(Ordering::Acquire) != uncaptured {
        Outcome::Failed(Failure::Uncaptured)
    } else {
        Outcome::Ok
    };
    if job.outcome == Outcome::Ok {
        // The view ends with this block, before the unmap.
        match lane.staging.slice(..).get_mapped_range() {
            Ok(view) => {
                for (x, bytes) in job.output.iter_mut().zip(view.as_chunks::<4>().0) {
                    *x = f32::from_ne_bytes(*bytes);
                }
            }
            Err(_) => job.outcome = Outcome::Failed(Failure::Mapping),
        }
    }
    if mapped != MAP_NONE {
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        lane.staging.unmap();
        let internal = pollster::block_on(internal.pop());
        let memory = pollster::block_on(memory.pop());
        let validation = pollster::block_on(validation.pop());
        // After a refused map the unmap's error is expected and dropped.
        if mapped == MAP_OK && (validation.is_some() || memory.is_some() || internal.is_some()) {
            job.outcome = Outcome::Failed(Failure::Mapping);
        }
    }
    if job.outcome != Outcome::Ok {
        job.output.fill(0.0);
    }
    job
}
