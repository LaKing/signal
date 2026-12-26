//! How an adapter holds its fill ([`AdapterConfig`]).

use super::{FilterSpec, JITTER_SECONDS, LoopParams, MAX_CHANNELS};

/// What a clock adapter carries and between which clocks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdapterConfig {
    /// Interleaved channels per frame, 1 to [`MAX_CHANNELS`].
    pub channels: usize,
    /// The pushing side's nominal rate, frames per second.
    pub source_rate: u32,
    /// The pulling side's nominal rate.
    pub dest_rate: u32,
    /// The pushing side's period (frames per push, the largest expected).
    pub source_period: usize,
    /// The pulling side's period.
    pub dest_period: usize,
    /// The most frames one pull piece makes; longer pulls run in pieces
    /// (the device's largest buffer, checked when the route is made).
    pub max_pull: usize,
    /// The jitter margin J to start with, seconds.
    pub jitter_seconds: f64,
    /// The drift loop's constants.
    pub loop_params: LoopParams,
}

impl AdapterConfig {
    /// A configuration with ADR 0052's defaults: J = 1 ms, the default
    /// loop, pieces up to four destination periods.
    pub fn new(
        channels: usize,
        source_rate: u32,
        dest_rate: u32,
        source_period: usize,
        dest_period: usize,
    ) -> AdapterConfig {
        AdapterConfig {
            channels,
            source_rate,
            dest_rate,
            source_period,
            dest_period,
            max_pull: 4 * dest_period.max(1),
            jitter_seconds: JITTER_SECONDS,
            loop_params: LoopParams::default(),
        }
    }

    /// The nominal step: source frames per output frame.
    pub fn nominal_step(&self) -> f64 {
        f64::from(self.source_rate) / f64::from(self.dest_rate)
    }

    /// The target fill F* in source frames for a jitter margin of `jitter`
    /// seconds: source period + destination period (in source frames) +
    /// J + the converter's half length (ADR 0052 §3).
    pub fn target_for(&self, jitter: f64) -> f64 {
        let spec = FilterSpec::for_rates(self.source_rate, self.dest_rate);
        self.source_period as f64
            + self.dest_period as f64 * self.nominal_step()
            + jitter * f64::from(self.source_rate)
            + spec.half() as f64
    }
}

/// Why an adapter could not be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterError {
    /// Channels outside 1 to [`MAX_CHANNELS`].
    Channels,
    /// A rate, period or piece of 0, or a ratio beyond 8.
    Shape,
    /// A jitter margin or loop constant negative or not finite.
    Loop,
    /// Rates no staging converts within ADR 0052 §4's targets
    /// ([`staging`](crate::adapter::decimator::staging)).
    Ratio,
}

impl std::fmt::Display for AdapterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AdapterError::Channels => {
                write!(f, "a clock adapter carries 1 to {MAX_CHANNELS} channels")
            }
            AdapterError::Loop => write!(
                f,
                "a clock adapter's jitter margin and loop constants must be finite and non-negative"
            ),
            AdapterError::Ratio => write!(
                f,
                "a clock adapter converts these rates only with a filter longer than it allows (ADR 0052 §4); halving the source rate does not reach them"
            ),
            AdapterError::Shape => write!(
                f,
                "a clock adapter needs nonzero rates and periods, at a ratio of at most 8"
            ),
        }
    }
}

impl std::error::Error for AdapterError {}
