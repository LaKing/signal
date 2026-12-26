//! The service that owns the device ([`GpuService`]).

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
#[cfg(any(test, feature = "test-hooks"))]
use std::time::Duration;
use std::time::Instant;

use super::channel::{Channel, ChannelId, Job, NEXT_CHANNEL, Probe};
#[cfg(feature = "noop")]
use super::inventory;
use super::worker::{Lane, MAP_NONE, gpu_thread};
use super::{
    AdapterIdentity, DRAINING, FaultCounts, GpuError, JOIN_MARGIN, Kernel, KernelKey, KernelSpec,
    Outcome, RUNNING, SHUTDOWN_TIMEOUT, STOPPED, ServiceState, Shared, ShutdownReport,
};
#[cfg(any(test, feature = "test-hooks"))]
use super::{INJECT_DISPATCH, INJECT_MAP, Injected};

/// The device service: adapter, device and the GPU thread. Made by a
/// [`DevicePool`](crate::pool::DevicePool), which owns it.
pub struct GpuService {
    pub(super) id: String,
    pub(super) adapter: String,
    identity: AdapterIdentity,
    pub(super) noop: bool,
    pub(super) device: wgpu::Device,
    pub(super) shared: Arc<Shared>,
    pub(super) lanes: Sender<Lane>,
    /// The one bind group layout every kernel and channel use.
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    kernels: Mutex<HashMap<KernelKey, Arc<Kernel>>>,
    /// Disconnected when the GPU thread has ended.
    ended: Mutex<Receiver<()>>,
    pub(super) thread: Option<JoinHandle<()>>,
}

impl fmt::Debug for GpuService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuService")
            .field("id", &self.id)
            .field("adapter", &self.adapter)
            .finish_non_exhaustive()
    }
}

impl GpuService {
    /// Tests only (feature `noop`): a service on wgpu's noop device, which
    /// validates kernels and moves jobs like a GPU but computes nothing; on
    /// its own, outside any pool (the service's own tests).
    #[cfg(feature = "noop")]
    #[doc(hidden)]
    pub fn start_noop() -> Result<GpuService, GpuError> {
        GpuService::on_adapter(inventory::noop_adapter()?, "noop-0".to_owned(), None)
    }

    /// Whether this is the noop device (tests only), which computes nothing.
    pub fn is_noop(&self) -> bool {
        self.noop
    }

    /// Creates the device of `adapter` on the calling thread, which should be
    /// the control thread (or the pool's watcher), and starts its GPU thread,
    /// `signal-gpu-<id>`. A loss wakes `wake`.
    pub(crate) fn on_adapter(
        adapter: wgpu::Adapter,
        id: String,
        wake: Option<Sender<()>>,
    ) -> Result<GpuService, GpuError> {
        let info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("signal-gpu"),
            ..wgpu::DeviceDescriptor::default()
        }))
        .map_err(|e| GpuError::NoDevice(e.to_string()))?;
        let shared = Arc::new(Shared {
            wake: wake.map(Mutex::new),
            ..Shared::default()
        });
        // An error no scope captured must not panic the GPU thread: it
        // fails the jobs in flight (their outcome is `Uncaptured`).
        let on_error = Arc::clone(&shared);
        device.on_uncaptured_error(Arc::new(move |error| {
            on_error.uncaptured.fetch_add(1, Ordering::AcqRel);
            on_error.note(error.to_string());
        }));
        let on_lost = Arc::clone(&shared);
        device.set_device_lost_callback(move |reason, message| {
            on_lost.lose(format!("device lost ({reason:?}): {message}"));
        });
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                // Checked per channel, when it is made (`channel`), so
                // channels of any size share one pipeline.
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("signal-gpu"),
            entries: &[storage(0, true), storage(1, false)],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("signal-gpu"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let (lanes, receiver) = mpsc::channel();
        let (ended_tx, ended) = mpsc::channel();
        let thread = {
            let (device, shared) = (device.clone(), Arc::clone(&shared));
            thread::Builder::new()
                .name(format!("signal-gpu-{id}"))
                .spawn(move || {
                    gpu_thread(&device, &queue, &shared, &receiver);
                    shared.advance(DRAINING, STOPPED);
                    shared.advance(RUNNING, STOPPED);
                    drop(ended_tx);
                })
                .map_err(|e| GpuError::NoDevice(e.to_string()))?
        };
        Ok(GpuService {
            id,
            adapter: format!("{} ({:?})", info.name, info.backend),
            identity: AdapterIdentity {
                backend: format!("{:?}", info.backend),
                name: info.name.clone(),
                vendor: info.vendor,
                device_id: info.device,
                driver: info.driver.clone(),
                driver_info: info.driver_info.clone(),
            },
            noop: info.backend == wgpu::Backend::Noop,
            device,
            shared,
            lanes,
            layout,
            pipeline_layout,
            kernels: Mutex::new(HashMap::new()),
            ended: Mutex::new(ended),
            thread: Some(thread),
        })
    }

    /// The adapter's name and backend.
    pub fn adapter(&self) -> &str {
        &self.adapter
    }

    /// The adapter as its backend describes it (M2.7-8).
    pub fn identity(&self) -> &AdapterIdentity {
        &self.identity
    }

    /// Its device's stable id (M2.7-2, [`inventory`](crate::inventory)).
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Jobs the GPU thread has started on the device since the start.
    pub fn jobs_run(&self) -> u64 {
        self.shared.jobs.load(Ordering::Relaxed)
    }

    /// The service's state.
    pub fn state(&self) -> ServiceState {
        self.shared.state()
    }

    /// Jobs that ended other than `Ok`, by reason, and the last device
    /// error. Control side only (it locks).
    pub fn faults(&self) -> FaultCounts {
        let n = |i: usize| {
            self.shared
                .faults
                .get(i)
                .map_or(0, |n| n.load(Ordering::Relaxed))
        };
        FaultCounts {
            validation: n(0),
            out_of_memory: n(1),
            internal: n(2),
            mapping: n(3),
            uncaptured: n(4),
            stopped: n(5),
            device_lost: n(6),
            uncaptured_errors: self.shared.uncaptured.load(Ordering::Acquire),
            last_error: self
                .shared
                .last_error
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        }
    }

    /// Test hook (AC3 of M2.6-4): publish every finished job `delay` late,
    /// as a slow GPU would; zero restores normal completion. Process-wide.
    /// Tests only (feature `test-hooks`).
    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)]
    pub fn set_completion_delay(&self, delay: Duration) {
        let us = u64::try_from(delay.as_micros()).unwrap_or(u64::MAX);
        self.shared.delay_us.store(us, Ordering::Relaxed);
    }

    /// Test hook (M2.7-5): the next job started on this service gets a real
    /// wgpu error. Tests only (feature `test-hooks`).
    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)]
    pub fn fail_next_job(&self, injected: Injected) {
        let code = match injected {
            Injected::Dispatch => INJECT_DISPATCH,
            Injected::Map => INJECT_MAP,
        };
        self.shared.inject.store(code, Ordering::Release);
    }

    /// Test hook (M2.7-5): destroys the device, as a lost GPU. Tests only
    /// (feature `test-hooks`).
    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)]
    pub fn lose_device(&self) {
        self.shared.lose("device lost (injected)".to_owned());
        self.device.destroy();
    }

    /// Test hook (M2.7-5): the most jobs that were in flight at once.
    /// Tests only (feature `test-hooks`).
    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)]
    pub fn peak_in_flight(&self) -> usize {
        self.shared.peak_in_flight.load(Ordering::Acquire)
    }

    /// Test hook (M2.7-5): the compiled pipelines in the cache. Tests only
    /// (feature `test-hooks`).
    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)]
    pub fn kernels_cached(&self) -> usize {
        self.kernels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// A channel of `jobs` jobs for `spec` (its pipeline compiled once per
    /// shader and entry point). Everything that could stop it from running
    /// is checked here, before real time: the workgroups and buffer sizes
    /// against the device's limits, the shader's bindings against the
    /// channel's, and (by recording one dispatch, never submitted) the
    /// buffers against the sizes the shader needs. Control thread only: it
    /// allocates and may compile a shader.
    pub fn channel(&self, spec: KernelSpec, jobs: usize) -> Result<Channel, GpuError> {
        if spec.input_words == 0 || spec.output_words == 0 || jobs == 0 {
            return Err(GpuError::Kernel(
                "a channel needs input, output and jobs".into(),
            ));
        }
        if self.state() != ServiceState::Running {
            return Err(GpuError::Stopped);
        }
        let limits = self.device.limits();
        let (x, y, z) = spec.workgroups;
        let most = limits.max_compute_workgroups_per_dimension;
        if [x, y, z].iter().any(|&n| n == 0 || n > most) {
            return Err(GpuError::Invalid(format!(
                "workgroups {:?}: each must be 1 to {most}",
                spec.workgroups
            )));
        }
        let bytes = |words: usize| u64::try_from(words.saturating_mul(size_of::<f32>()));
        let most = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        for (name, words) in [("input", spec.input_words), ("output", spec.output_words)] {
            if bytes(words).map_or(true, |b| b > most) {
                return Err(GpuError::Invalid(format!(
                    "{name} of {words} words exceeds the device's {most} bytes"
                )));
            }
        }
        let size = |words| bytes(words).unwrap_or(u64::MAX);
        let kernel = self.kernel(spec)?;
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let memory = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let buffer = |label, size, usage| {
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        use wgpu::BufferUsages as U;
        let input = buffer("input", size(spec.input_words), U::STORAGE | U::COPY_DST);
        let output = buffer("output", size(spec.output_words), U::STORAGE | U::COPY_SRC);
        let staging = buffer(
            "staging",
            size(spec.output_words),
            U::MAP_READ | U::COPY_DST,
        );
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("signal-gpu"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        // The trial: one dispatch recorded, never submitted. wgpu checks the
        // bound buffers against the shader's sizes when it records it.
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&kernel.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(x, y, z);
        }
        drop(encoder.finish());
        let memory = pollster::block_on(memory.pop());
        let validation = pollster::block_on(validation.pop());
        if let Some(error) = validation.or(memory) {
            return Err(GpuError::Invalid(error.to_string()));
        }
        let id = ChannelId(NEXT_CHANNEL.fetch_add(1, Ordering::Relaxed));
        let (submit, consumer) = rtrb::RingBuffer::new(jobs);
        let (producer, done) = rtrb::RingBuffer::new(jobs);
        let mut free = Vec::with_capacity(jobs);
        for _ in 0..jobs {
            free.push(Job {
                owner: id,
                seq: 0,
                outcome: Outcome::Ok,
                input: vec![0.0; spec.input_words].into_boxed_slice(),
                output: vec![0.0; spec.output_words].into_boxed_slice(),
            });
        }
        let probe = Arc::new(Probe::default());
        let lane = Lane {
            jobs: consumer,
            done: producer,
            held: VecDeque::with_capacity(jobs),
            kernel,
            workgroups: spec.workgroups,
            bind_group,
            input,
            output,
            staging,
            bytes: vec![0; spec.input_words * size_of::<f32>()],
            probe: Arc::clone(&probe),
            mapped: Arc::new(AtomicU8::new(MAP_NONE)),
            flight: None,
        };
        self.lanes.send(lane).map_err(|_| GpuError::Stopped)?;
        Ok(Channel {
            id,
            submit,
            done,
            free,
            probe,
            service: Arc::clone(&self.shared),
        })
    }

    pub(super) fn kernel(&self, spec: KernelSpec) -> Result<Arc<Kernel>, GpuError> {
        let key = (spec.wgsl, spec.entry);
        let mut kernels = self.kernels.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(kernel) = kernels.get(&key) {
            return Ok(Arc::clone(kernel));
        }
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(spec.entry),
                source: wgpu::ShaderSource::Wgsl(spec.wgsl.into()),
            });
        // The explicit layout: a shader that uses any other group or binding,
        // or these with another access, is refused here.
        let pipeline = self
            .device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(spec.entry),
                layout: Some(&self.pipeline_layout),
                module: &module,
                entry_point: Some(spec.entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            });
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(GpuError::Kernel(error.to_string()));
        }
        let kernel = Arc::new(Kernel { pipeline });
        kernels.insert(key, Arc::clone(&kernel));
        Ok(kernel)
    }

    /// Shuts the service down: no new job starts, the jobs in flight and
    /// held results get up to [`SHUTDOWN_TIMEOUT`] to finish, and the GPU
    /// thread is joined only once it has ended; if it has not ended within
    /// [`SHUTDOWN_TIMEOUT`] + [`JOIN_MARGIN`], it is left (not joined) and
    /// the report says so. Never waits longer. Control thread.
    pub fn shutdown(&mut self) -> ShutdownReport {
        let start = Instant::now();
        self.shared.stop.store(true, Ordering::Release);
        self.shared.advance(RUNNING, DRAINING);
        let mut timed_out = false;
        if let Some(thread) = self.thread.take() {
            let ended = self.ended.get_mut().unwrap_or_else(PoisonError::into_inner);
            match ended.recv_timeout(SHUTDOWN_TIMEOUT + JOIN_MARGIN) {
                Err(RecvTimeoutError::Timeout) => timed_out = true,
                Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                    let _ = thread.join();
                }
            }
        }
        ShutdownReport {
            final_state: self.state(),
            elapsed: start.elapsed(),
            abandoned_jobs: self.shared.abandoned.load(Ordering::Acquire),
            timed_out,
        }
    }
}

impl Drop for GpuService {
    fn drop(&mut self) {
        if self.thread.is_some() {
            let report = self.shutdown();
            if report.timed_out || report.abandoned_jobs > 0 {
                eprintln!("signal-gpu: {report}");
            }
        }
    }
}
