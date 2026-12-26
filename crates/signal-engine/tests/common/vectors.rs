//! Fixture primitives with vector ports.

// Each test binary uses part of this module.
#![allow(dead_code, unused_imports)]

use signal_core::{
    DirectPrimitive, Feedthrough, Inputs, ModuleDescriptor, Outputs, PrepareContext,
    StateOutputPrimitive,
};

use super::descriptor;

/// A signal to a vector of N: element `e` is `in · gain · (e + 1) / N`.
pub(super) struct VSpread;

impl DirectPrimitive for VSpread {
    fn describe() -> ModuleDescriptor {
        descriptor("test.vspread", &[], &[], Feedthrough::Direct, None)
    }
    fn prepare(&mut self, _ctx: &PrepareContext) {}
    fn reset(&mut self) {}
    fn process(&mut self, inputs: &Inputs<'_>, outputs: &mut Outputs<'_>) {
        let n = outputs.signals().count() as f64;
        let (x, g) = (inputs.signal(0), inputs.parameter(0));
        for (e, row) in outputs.signals().enumerate() {
            let w = (e + 1) as f64 / n;
            for (out, (x, g)) in row.iter_mut().zip(x.iter().zip(g)) {
                *out = x * g * w;
            }
        }
    }
}

/// Each element times `gain`.
pub(super) struct VGain;

impl DirectPrimitive for VGain {
    fn describe() -> ModuleDescriptor {
        descriptor("test.vgain", &[], &[], Feedthrough::Direct, None)
    }
    fn prepare(&mut self, _ctx: &PrepareContext) {}
    fn reset(&mut self) {}
    fn process(&mut self, inputs: &Inputs<'_>, outputs: &mut Outputs<'_>) {
        let g = inputs.parameter(0);
        for (e, row) in outputs.signals().enumerate() {
            for (out, (x, g)) in row.iter_mut().zip(inputs.signal(e).iter().zip(g)) {
                *out = x * g;
            }
        }
    }
}

/// The elements summed in order, times `gain`.
pub(super) struct VMix;

impl DirectPrimitive for VMix {
    fn describe() -> ModuleDescriptor {
        descriptor("test.vmix", &[], &[], Feedthrough::Direct, None)
    }
    fn prepare(&mut self, _ctx: &PrepareContext) {}
    fn reset(&mut self) {}
    fn process(&mut self, inputs: &Inputs<'_>, outputs: &mut Outputs<'_>) {
        let g = inputs.parameter(0);
        let rows = inputs.signal_rows();
        for (t, out) in outputs.signal(0).iter_mut().enumerate() {
            let mut sum = 0.0;
            for e in 0..rows {
                sum += inputs.signal(e)[t];
            }
            *out = sum * g[t];
        }
    }
}

/// Vectors `a` and `b` summed element by element: element `e` is
/// `0 + a[e] + b[e]`.
pub(super) struct VAdd;

impl DirectPrimitive for VAdd {
    fn describe() -> ModuleDescriptor {
        descriptor("test.vadd", &[], &[], Feedthrough::Direct, None)
    }
    fn prepare(&mut self, _ctx: &PrepareContext) {}
    fn reset(&mut self) {}
    fn process(&mut self, inputs: &Inputs<'_>, outputs: &mut Outputs<'_>) {
        let n = outputs.signals().count();
        for (e, row) in outputs.signals().enumerate() {
            let (a, b) = (inputs.signal(e), inputs.signal(n + e));
            for (out, (a, b)) in row.iter_mut().zip(a.iter().zip(b)) {
                *out = 0.0 + a + b;
            }
        }
    }
}

/// A unit delay per element (up to 256).
pub(super) struct VDelay {
    pub(super) state: Vec<f64>,
}

impl StateOutputPrimitive for VDelay {
    fn describe() -> ModuleDescriptor {
        descriptor("test.vdelay", &[], &[], Feedthrough::StateOutput, None)
    }
    fn prepare(&mut self, _ctx: &PrepareContext) {
        self.state.fill(0.0);
    }
    fn reset(&mut self) {
        self.state.fill(0.0);
    }
    fn emit(&self, outputs: &mut Outputs<'_>) {
        for (row, &value) in outputs.signals().zip(&self.state) {
            row.fill(value);
        }
    }
    fn absorb(&mut self, inputs: &Inputs<'_>) {
        for (e, state) in self.state.iter_mut().enumerate().take(inputs.signal_rows()) {
            if let Some(&x) = inputs.signal(e).last() {
                *state = x;
            }
        }
    }
}
