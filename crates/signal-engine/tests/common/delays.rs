//! Fixture primitives whose output waits a frame, and that fail on demand.

// Each test binary uses part of this module.
#![allow(dead_code, unused_imports)]

use signal_core::Direction::{In, Out};
use signal_core::PortKind::{Audio, Control, Trigger};
use signal_core::PortShape::{Events, Signal};
use signal_core::{
    Feedthrough, Inputs, ModuleDescriptor, Outputs, PrepareContext, StateOutputPrimitive,
};

use super::latent::{MIXED_BLOCK, MIXED_LATENT, MixedLatent, latent_registry};
use super::plans::{
    addr, base_trace, config_threads, engine, engine_seeded, engine_threads, ext, output_trace,
    port_addr, ramp, random_order, trace,
};
use super::{FAIL_STATE, descriptor, failing_here, first, port, write};

/// `out[n] = in[n − 1]`, `out[0] = 0` (state-output).
pub const UNIT_DELAY: ModuleDescriptor = descriptor(
    "test.unit_delay",
    &[
        port("in", In, Signal, Audio),
        port("out", Out, Signal, Audio),
    ],
    &[],
    Feedthrough::StateOutput,
    None,
);

#[derive(Default)]
pub struct UnitDelay {
    pub(super) last: f64,
}

impl StateOutputPrimitive for UnitDelay {
    fn describe() -> ModuleDescriptor {
        UNIT_DELAY
    }
    fn prepare(&mut self, _ctx: &PrepareContext) {
        self.last = 0.0;
    }
    fn reset(&mut self) {
        self.last = 0.0;
    }
    fn emit(&self, outputs: &mut Outputs<'_>) {
        write(outputs, 0, self.last);
    }
    fn absorb(&mut self, inputs: &Inputs<'_>) {
        self.last = first(inputs.signal(0));
    }
}

/// `out[n]` = events absorbed in frames before *n* (state-output).
pub const EVENT_DELAY: ModuleDescriptor = descriptor(
    "test.event_delay",
    &[
        port("in", In, Events, Trigger),
        port("out", Out, Signal, Control),
    ],
    &[],
    Feedthrough::StateOutput,
    None,
);

#[derive(Default)]
pub struct EventDelay {
    pub(super) count: f64,
}

impl StateOutputPrimitive for EventDelay {
    fn describe() -> ModuleDescriptor {
        EVENT_DELAY
    }
    fn prepare(&mut self, _ctx: &PrepareContext) {
        self.count = 0.0;
    }
    fn reset(&mut self) {
        self.count = 0.0;
    }
    fn emit(&self, outputs: &mut Outputs<'_>) {
        write(outputs, 0, self.count);
    }
    fn absorb(&mut self, inputs: &Inputs<'_>) {
        self.count += inputs.events(0).len() as f64;
    }
}

#[derive(Default)]
pub struct FailState {
    pub(super) last: f64,
    /// Frames absorbed: the frame `emit` is called for.
    pub(super) frame: f64,
    pub(super) at: f64,
    nan: bool,
    pub(super) absorb: bool,
}

impl StateOutputPrimitive for FailState {
    fn describe() -> ModuleDescriptor {
        FAIL_STATE
    }
    fn prepare(&mut self, _ctx: &PrepareContext) {
        *self = FailState {
            at: -1.0,
            ..FailState::default()
        };
    }
    fn reset(&mut self) {
        self.last = 0.0;
    }
    fn emit(&self, outputs: &mut Outputs<'_>) {
        if !self.absorb && self.frame == self.at {
            failing_here();
            if self.nan {
                write(outputs, 0, f64::NAN);
                return;
            }
            panic!("test.fail_state: a module panics in emit");
        }
        write(outputs, 0, self.last);
    }
    fn absorb(&mut self, inputs: &Inputs<'_>) {
        self.at = first(inputs.parameter(0));
        self.nan = first(inputs.parameter(1)) > 0.5;
        self.absorb = first(inputs.parameter(2)) > 0.5;
        if self.absorb && self.frame == self.at {
            failing_here();
            panic!("test.fail_state: a module panics in absorb");
        }
        self.last = first(inputs.signal(0));
        self.frame += 1.0;
    }
}
