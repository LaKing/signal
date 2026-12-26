//! The arguments of `signal play`.

use std::path::PathBuf;

use clap::{Args, ValueEnum};
use signal_engine::{Computation, RtPolicy};

/// Which driver plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum DriverKind {
    /// The audio device, through CoreAudio.
    Coreaudio,
    /// No device: the null driver, at real-time pace or `--fast`.
    Null,
}

/// Arguments of `signal play`.
#[derive(Args)]
pub(crate) struct PlayArgs {
    /// The project folder (containing project.toml), or a .signal file
    /// (played from a temporary copy).
    pub(crate) project: PathBuf,
    /// The output device's name (see `signal devices`); the default output
    /// device without it.
    #[arg(long)]
    pub(crate) device: Option<String>,
    /// The device buffer to request, in frames.
    #[arg(long, default_value_t = 128, value_parser = clap::value_parser!(u32).range(1..))]
    pub(crate) buffer: u32,
    /// Play this many seconds (rounded to the nearest frame). Without it,
    /// play until Enter is pressed or stdin closes.
    #[arg(long)]
    pub(crate) seconds: Option<f64>,
    /// Poll the project folder every 100 ms and apply changes live; a
    /// project that does not load keeps the last good version playing.
    #[arg(long)]
    pub(crate) watch: bool,
    /// Write the session (docs/session-format.md) to this new directory at
    /// the end, for `signal replay`.
    #[arg(long)]
    pub(crate) record_session: Option<PathBuf>,
    /// The driver.
    #[arg(long, value_enum, default_value_t = DriverKind::Coreaudio)]
    pub(crate) driver: DriverKind,
    /// Null driver only: run as fast as possible instead of in real time.
    #[arg(long)]
    pub(crate) fast: bool,
    /// Null driver only: write the output to this WAV file at the end (kept
    /// in memory while playing): with `--route`, mapped onto device channels
    /// as a device of as many channels as the routes need would get them.
    #[arg(long)]
    pub(crate) record_audio: Option<PathBuf>,
    /// With --record-session: also record each delivered result of a latent
    /// (GPU-backed) module, so that replay does not need the same GPU.
    #[arg(long)]
    pub(crate) record_boundary_data: bool,
    /// Threads a block runs on, the audio thread included (0: two thirds
    /// of the performance cores; 1: no worker threads). The output is
    /// identical for every count.
    #[arg(long, default_value_t = 0)]
    pub(crate) threads: u32,
    /// How idle worker threads wait and are woken: park50 (the default),
    /// budget-spin, semaphore or fanout (docs/realtime-rules.md "Wake
    /// policies"). Timing only: the output is identical for every policy.
    #[arg(long, value_parser = parse_policy, default_value = "park50")]
    pub(crate) rt_policy: RtPolicy,
    /// The workers' time-constraint computation, as a fraction of the
    /// device period (more than 0, at most 1); budget-spin spins within it.
    #[arg(long, value_parser = parse_computation, default_value = "0.25")]
    pub(crate) rt_computation: Computation,
    /// Record the wake-up trace (each worker's wake latency, the first and
    /// last worker joining, the slowest task, per callback) and report it.
    #[arg(long)]
    pub(crate) rt_trace: bool,
    /// Plays role ROLE on these device channels of the output device, for
    /// this run only (ADR 0038 §6, M4.1): `--route cue=3,4`. Repeatable;
    /// `main` plays on channels 1 to its width without one, and a role
    /// with none is not heard. `--route cue@DEVICE=1,2` plays it on another
    /// output device, by name, through a clock adapter (ADR 0052).
    #[arg(long, value_name = "ROLE[@DEVICE]=CHANNELS", value_parser = parse_route)]
    pub(crate) route: Vec<RouteArg>,
    /// Captures role ROLE from these input channels, for this run only
    /// (ADR 0038 §4, §7): `--capture voice@AT2020USB+=1`. Without a device,
    /// the system's default input; repeatable. A capture role with none
    /// captures main's; main without one, the default input's channels 1
    /// to its width. Through a clock adapter when the input is not the
    /// output device (ADR 0052 §8). CoreAudio only.
    #[arg(long, value_name = "ROLE[@DEVICE]=CHANNELS", value_parser = parse_route)]
    pub(crate) capture: Vec<RouteArg>,
    /// Sends the `dmx` slots of role ROLE as Art-Net (ADR 0057 §2), for
    /// this run only: `--artnet lights=2.0.0.1/0` (port 6454 and universe 0
    /// unless written). Repeatable; a `dmx` role without one is not sent.
    /// `signal play` only: `signal ui` binds it in the Setup.
    #[arg(long, value_name = "ROLE=IP[:PORT][/UNIVERSE]", value_parser = parse_artnet_arg)]
    pub(crate) artnet: Vec<(String, signal_output::ArtNetTarget)>,
    /// Takes the `osc` slots of role ROLE from OSC messages received on
    /// this address (ADR 0057 §1), for this run only: `--osc
    /// surface=0.0.0.0:9000`; a value `<name>` of the slot reads the last
    /// `/<role>/<name>` message's number. Repeatable; a role without one
    /// reads 0. `signal play` only: `signal ui` binds it in the Setup.
    #[arg(long, value_name = "ROLE=IP:PORT", value_parser = parse_osc_arg)]
    pub(crate) osc: Vec<(String, String)>,
    /// Takes the `midi` slots of role ROLE from the MIDI sources whose
    /// names contain NAME (`*`: every source) through CoreMIDI (ADR 0057
    /// §1, §3), for this run only: `--midi keys=Arturia`. Repeatable; a
    /// role without one reads 0. `signal play` only: `signal ui` binds it
    /// in the Setup.
    #[arg(long, value_name = "ROLE=NAME")]
    pub(crate) midi: Vec<String>,
}

/// `--osc`'s value: `role=IP:PORT`.
pub(crate) fn parse_osc_arg(text: &str) -> Result<(String, String), String> {
    let (role, address) = text
        .split_once('=')
        .ok_or_else(|| format!("`{text}` is not ROLE=IP:PORT (surface=0.0.0.0:9000)"))?;
    if !signal_project::device::valid_role(role) {
        return Err(format!("`{role}` is not a role: [a-z][a-z0-9_]*"));
    }
    address
        .parse::<std::net::SocketAddr>()
        .map_err(|_| format!("`{address}` is not IP:PORT"))?;
    Ok((role.to_owned(), address.to_owned()))
}

/// `--artnet`'s value: `role=IP[:PORT][/UNIVERSE]`.
pub(crate) fn parse_artnet_arg(
    text: &str,
) -> Result<(String, signal_output::ArtNetTarget), String> {
    let (role, target) = text
        .split_once('=')
        .ok_or_else(|| format!("`{text}` is not ROLE=IP[:PORT][/UNIVERSE] (lights=2.0.0.1)"))?;
    if !signal_project::device::valid_role(role) {
        return Err(format!("`{role}` is not a role: [a-z][a-z0-9_]*"));
    }
    Ok((role.to_owned(), signal_output::parse_artnet(target)?))
}

/// One `--route`: a role, the device it plays on (`None`: the output
/// device) and its channels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RouteArg {
    pub(crate) role: String,
    pub(crate) device: Option<String>,
    pub(crate) channels: Vec<u16>,
}

/// `--route`'s value: `role=3,4` or `role@Device name=1,2`.
pub(crate) fn parse_route(text: &str) -> Result<RouteArg, String> {
    let (target, channels) = text
        .rsplit_once('=')
        .ok_or_else(|| format!("`{text}` is not ROLE[@DEVICE]=CHANNELS (cue=3,4)"))?;
    let (role, device) = match target.split_once('@') {
        Some((role, device)) if !device.trim().is_empty() => (role, Some(device.trim().to_owned())),
        Some(_) => return Err(format!("`{text}`: no device after `@`")),
        None => (target, None),
    };
    if !signal_project::device::valid_role(role) {
        return Err(format!("`{role}` is not a role: [a-z][a-z0-9_]*"));
    }
    let channels = channels
        .split(',')
        .map(|c| match c.trim().parse::<u16>() {
            Ok(n) if n > 0 => Ok(n),
            _ => Err(format!("'{}' is not a device channel (1, 2, …)", c.trim())),
        })
        .collect::<Result<Vec<u16>, String>>()?;
    Ok(RouteArg {
        role: role.to_owned(),
        device,
        channels,
    })
}

/// `--rt-policy`'s value.
pub(crate) fn parse_policy(name: &str) -> Result<RtPolicy, String> {
    RtPolicy::from_name(name).ok_or_else(|| {
        let names: Vec<&str> = RtPolicy::ALL.iter().map(|p| p.name()).collect();
        format!("`{name}` is not one of {}", names.join(", "))
    })
}

/// `--rt-computation`'s value.
pub(crate) fn parse_computation(text: &str) -> Result<Computation, String> {
    text.parse::<f64>()
        .ok()
        .and_then(Computation::from_fraction)
        .ok_or_else(|| format!("`{text}` is not a fraction of the period above 0 and at most 1"))
}
