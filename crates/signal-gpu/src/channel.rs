//! One module's jobs to the GPU and back ([`Channel`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
#[cfg(any(test, feature = "test-hooks"))]
use std::time::Duration;

use super::{KernelSpec, LOST, Outcome, Shared};

/// A channel's identity, carried by each of its jobs. Unique in the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ChannelId(pub(super) u64);

pub(super) static NEXT_CHANNEL: AtomicU64 = AtomicU64::new(1);

/// One job's buffers, moved (never copied, never freed) between a module and
/// the GPU thread.
#[derive(Debug)]
pub struct Job {
    pub(super) owner: ChannelId,
    pub(super) seq: u64,
    pub(super) outcome: Outcome,
    pub(super) input: Box<[f32]>,
    pub(super) output: Box<[f32]>,
}

impl Job {
    /// The sequence number it was submitted with.
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// The channel it belongs to.
    pub fn owner(&self) -> ChannelId {
        self.owner
    }

    /// How it ended, once done.
    pub fn outcome(&self) -> Outcome {
        self.outcome
    }

    /// Whether it ended other than [`Outcome::Ok`] (its output is then 0).
    pub fn failed(&self) -> bool {
        self.outcome != Outcome::Ok
    }

    /// Its output, once done.
    pub fn output(&self) -> &[f32] {
        &self.output
    }
}

/// What a channel and its lane on the GPU thread share besides the queues.
#[derive(Debug, Default)]
pub(super) struct Probe {
    /// Test hook: each job stays in flight at least this many µs.
    pub(super) delay_us: AtomicU64,
    /// The workgroups last dispatched for the channel (x, y, z).
    pub(super) dispatched: [AtomicU32; 3],
}

/// A module's end of the service: a fixed pool of jobs. Real-time safe:
/// nothing here blocks, locks or allocates, and no job is ever dropped
/// here (they are dropped with the channel, on the control thread).
#[derive(Debug)]
pub struct Channel {
    pub(super) id: ChannelId,
    pub(super) submit: rtrb::Producer<Job>,
    pub(super) done: rtrb::Consumer<Job>,
    /// The free jobs; its capacity is every job, so a push never allocates.
    pub(super) free: Vec<Job>,
    /// Read only by the test hooks.
    #[cfg_attr(not(any(test, feature = "test-hooks")), allow(dead_code))]
    pub(super) probe: Arc<Probe>,
    /// Its service's state, for [`service_lost`](Channel::service_lost).
    pub(super) service: Arc<Shared>,
}

impl Channel {
    /// Its identity, which its jobs carry.
    pub fn id(&self) -> ChannelId {
        self.id
    }

    /// Submits a job with `seq` whose input `fill` writes. Returns `false`
    /// (and submits nothing) when every job is in flight or held.
    pub fn submit(&mut self, seq: u64, fill: impl FnOnce(&mut [f32])) -> bool {
        let Some(mut job) = self.free.pop() else {
            return false;
        };
        job.seq = seq;
        job.outcome = Outcome::Ok;
        fill(&mut job.input);
        match self.submit.push(job) {
            Ok(()) => true,
            Err(rtrb::PushError::Full(job)) => {
                self.free.push(job);
                false
            }
        }
    }

    /// Jobs in the pool, ready for [`submit`](Channel::submit). Neither
    /// blocks, locks nor allocates.
    pub fn free_jobs(&self) -> usize {
        self.free.len()
    }

    /// The sequence number of the oldest finished job not yet taken.
    pub fn peek_done(&self) -> Option<u64> {
        self.done.peek().ok().map(|job| job.seq)
    }

    /// Takes the oldest finished job; give it back with [`recycle`](Channel::recycle).
    pub fn take_done(&mut self) -> Option<Job> {
        self.done.pop().ok()
    }

    /// Returns a job taken with [`take_done`](Channel::take_done) to the pool.
    /// Another channel's job is refused and handed back (as is one the pool
    /// has no room for): it is never dropped here, so this neither allocates
    /// nor frees; drop a refused job outside real time.
    #[must_use = "a refused job must be kept, to be dropped outside real time"]
    pub fn recycle(&mut self, job: Job) -> Result<(), Job> {
        if job.owner != self.id || self.free.len() >= self.free.capacity() {
            return Err(job);
        }
        self.free.push(job);
        Ok(())
    }

    /// Whether the GPU thread is gone: nothing in flight will come back.
    pub fn is_lost(&self) -> bool {
        self.done.is_abandoned() && self.done.is_empty()
    }

    /// Whether its service's device was lost (M2.7-2: why its jobs no longer
    /// come back). An atomic load: real-time safe.
    pub fn service_lost(&self) -> bool {
        self.service.is_lost()
    }

    /// A channel of `jobs` jobs of `spec` on no device (M2.7-2): made for an
    /// instance prepared while its device is lost, so that the pool can
    /// offer it a replacement. It is lost at once; what it is given never
    /// comes back. Control side: it allocates.
    pub(crate) fn detached(spec: KernelSpec, jobs: usize) -> Channel {
        let id = ChannelId(NEXT_CHANNEL.fetch_add(1, Ordering::Relaxed));
        let (submit, _gone) = rtrb::RingBuffer::new(jobs.max(1));
        let (_never, done) = rtrb::RingBuffer::new(jobs.max(1));
        let free = (0..jobs)
            .map(|_| Job {
                owner: id,
                seq: 0,
                outcome: Outcome::Ok,
                input: vec![0.0; spec.input_words].into_boxed_slice(),
                output: vec![0.0; spec.output_words].into_boxed_slice(),
            })
            .collect();
        let service = Shared::default();
        service.state.store(LOST, Ordering::Release);
        Channel {
            id,
            submit,
            done,
            free,
            probe: Arc::new(Probe::default()),
            service: Arc::new(service),
        }
    }

    /// Test hook (M2.7-5): every job of this channel stays in flight at
    /// least `delay`, as on a slow GPU, holding its place in the device's
    /// bound; other channels are not held back. Tests only (feature
    /// `test-hooks`).
    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)]
    pub fn set_execution_delay(&self, delay: Duration) {
        let us = u64::try_from(delay.as_micros()).unwrap_or(u64::MAX);
        self.probe.delay_us.store(us, Ordering::Relaxed);
    }

    /// Test hook (M2.7-5): the workgroups the GPU thread last dispatched for
    /// this channel. Tests only (feature `test-hooks`).
    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)]
    pub fn last_dispatch(&self) -> Option<(u32, u32, u32)> {
        let [x, y, z] = &self.probe.dispatched;
        let d = (
            x.load(Ordering::Acquire),
            y.load(Ordering::Acquire),
            z.load(Ordering::Acquire),
        );
        (d != (0, 0, 0)).then_some(d)
    }
}
