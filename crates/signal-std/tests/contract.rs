//! Every `std.*` primitive passes all seven checks of the contract suite
//! (`docs/module-contract.md`, "Testing a primitive"), `no_allocation` under
//! the counting allocator included. Each type is taken from the registry that
//! `signal_std::register` fills, so this also covers what is registered.

use signal_core::{ModuleType, Registry};

#[path = "contract/after_an_edit.rs"]
mod after_an_edit;
#[path = "contract/audition.rs"]
mod audition;
#[path = "contract/follow_mode.rs"]
mod follow_mode;
#[path = "contract/modulation.rs"]
mod modulation;

signal_contract::install_counting_allocator!();

/// The registered type `name`.
fn std_type(name: &str) -> ModuleType {
    let mut registry = Registry::new();
    signal_std::register(&mut registry).expect("std names are unique");
    *registry
        .get(name)
        .unwrap_or_else(|| panic!("{name} is registered"))
}

mod sine_osc {
    signal_contract::contract_tests!(super::std_type("std.sine_osc"));
}

mod exp_env {
    signal_contract::contract_tests!(super::std_type("std.exp_env"));
}

mod mul {
    signal_contract::contract_tests!(super::std_type("std.mul"));
}

mod add {
    signal_contract::contract_tests!(super::std_type("std.add"));
}

mod merge {
    signal_contract::contract_tests!(super::std_type("std.merge"));
}

mod tanh_shaper {
    signal_contract::contract_tests!(super::std_type("std.tanh_shaper"));
}

mod tanh_shaper_os8 {
    signal_contract::contract_tests!(super::std_type("std.tanh_shaper_os8"));
}

mod dc_block {
    signal_contract::contract_tests!(super::std_type("std.dc_block"));
}

mod unit_delay {
    signal_contract::contract_tests!(super::std_type("std.unit_delay"));
}

mod lfo {
    signal_contract::contract_tests!(super::std_type("std.lfo"));
}

mod noise {
    signal_contract::contract_tests!(super::std_type("std.noise"));
}

mod transport {
    signal_contract::contract_tests!(super::std_type("std.transport"));
}

mod playhead {
    signal_contract::contract_tests!(super::std_type("std.playhead"));
}

mod prefer {
    signal_contract::contract_tests!(super::std_type("std.prefer"));
}

mod audio_out {
    signal_contract::contract_tests!(super::std_type("std.audio_out"));
}

mod audio_tap {
    signal_contract::contract_tests!(super::std_type("std.audio_tap"));
}

mod osc {
    signal_contract::contract_tests!(super::std_type("std.osc"));
}

mod svf {
    signal_contract::contract_tests!(super::std_type("std.svf"));
}

mod onepole {
    signal_contract::contract_tests!(super::std_type("std.onepole"));
}

mod ladder {
    signal_contract::contract_tests!(super::std_type("std.ladder"));
}

mod adsr {
    signal_contract::contract_tests!(super::std_type("std.adsr"));
}

mod lag {
    signal_contract::contract_tests!(super::std_type("std.lag"));
}

mod delay {
    signal_contract::contract_tests!(super::std_type("std.delay"));
}

mod mix {
    signal_contract::contract_tests!(super::std_type("std.mix"));
}

mod pan {
    signal_contract::contract_tests!(super::std_type("std.pan"));
}

mod gain {
    signal_contract::contract_tests!(super::std_type("std.gain"));
}

mod sub {
    signal_contract::contract_tests!(super::std_type("std.sub"));
}

mod min {
    signal_contract::contract_tests!(super::std_type("std.min"));
}

mod max {
    signal_contract::contract_tests!(super::std_type("std.max"));
}

mod abs {
    signal_contract::contract_tests!(super::std_type("std.abs"));
}

mod scale {
    signal_contract::contract_tests!(super::std_type("std.scale"));
}

mod clamp {
    signal_contract::contract_tests!(super::std_type("std.clamp"));
}

mod sample_hold {
    signal_contract::contract_tests!(super::std_type("std.sample_hold"));
}

mod edge {
    signal_contract::contract_tests!(super::std_type("std.edge"));
}

mod clock_div {
    signal_contract::contract_tests!(super::std_type("std.clock_div"));
}

mod step_seq {
    signal_contract::contract_tests!(super::std_type("std.step_seq"));
}

mod note_seq {
    signal_contract::contract_tests!(super::std_type("std.note_seq"));
}

mod step_seq8 {
    signal_contract::contract_tests!(super::std_type("std.step_seq8"));
}

mod string {
    signal_contract::contract_tests!(super::std_type("std.string"));
}

mod modal {
    signal_contract::contract_tests!(super::std_type("std.modal"));
}

mod mass_spring {
    signal_contract::contract_tests!(super::std_type("std.mass_spring"));
}

mod exciter {
    signal_contract::contract_tests!(super::std_type("std.exciter"));
}

mod count {
    signal_contract::contract_tests!(super::std_type("std.count"));
}

mod particles {
    signal_contract::contract_tests!(super::std_type("std.particles"));
}

mod mesh2d {
    signal_contract::contract_tests!(super::std_type("std.mesh2d"));
}

mod mesh2d_audio {
    signal_contract::contract_tests!(super::std_type("std.mesh2d_audio"));
}

mod body2d {
    signal_contract::contract_tests!(super::std_type("std.body2d"));
}

mod div {
    signal_contract::contract_tests!(super::std_type("std.div"));
}

mod neg {
    signal_contract::contract_tests!(super::std_type("std.neg"));
}

mod modulo {
    signal_contract::contract_tests!(super::std_type("std.mod"));
}

mod fract {
    signal_contract::contract_tests!(super::std_type("std.fract"));
}

mod floor {
    signal_contract::contract_tests!(super::std_type("std.floor"));
}

mod round {
    signal_contract::contract_tests!(super::std_type("std.round"));
}

mod sign {
    signal_contract::contract_tests!(super::std_type("std.sign"));
}

mod sqrt {
    signal_contract::contract_tests!(super::std_type("std.sqrt"));
}

mod exp {
    signal_contract::contract_tests!(super::std_type("std.exp"));
}

mod log {
    signal_contract::contract_tests!(super::std_type("std.log"));
}

mod pow {
    signal_contract::contract_tests!(super::std_type("std.pow"));
}

mod sin {
    signal_contract::contract_tests!(super::std_type("std.sin"));
}

mod cos {
    signal_contract::contract_tests!(super::std_type("std.cos"));
}

mod tan {
    signal_contract::contract_tests!(super::std_type("std.tan"));
}

mod tanh {
    signal_contract::contract_tests!(super::std_type("std.tanh"));
}

mod atan2 {
    signal_contract::contract_tests!(super::std_type("std.atan2"));
}

mod sin_cycles {
    signal_contract::contract_tests!(super::std_type("std.sin_cycles"));
}

mod constant {
    signal_contract::contract_tests!(super::std_type("std.const"));
}

mod sample_rate {
    signal_contract::contract_tests!(super::std_type("std.sample_rate"));
}

mod frames {
    signal_contract::contract_tests!(super::std_type("std.frames"));
}

mod compare {
    signal_contract::contract_tests!(super::std_type("std.compare"));
}

mod select {
    signal_contract::contract_tests!(super::std_type("std.select"));
}

mod and {
    signal_contract::contract_tests!(super::std_type("std.and"));
}

mod or {
    signal_contract::contract_tests!(super::std_type("std.or"));
}

mod not {
    signal_contract::contract_tests!(super::std_type("std.not"));
}

mod phasor {
    signal_contract::contract_tests!(super::std_type("std.phasor"));
}

mod counter {
    signal_contract::contract_tests!(super::std_type("std.counter"));
}

mod integrator {
    signal_contract::contract_tests!(super::std_type("std.integrator"));
}

mod buffer1k {
    signal_contract::contract_tests!(super::std_type("std.buffer1k"));
}

mod buffer64k {
    signal_contract::contract_tests!(super::std_type("std.buffer64k"));
}

mod buffer1m {
    signal_contract::contract_tests!(super::std_type("std.buffer1m"));
}

mod latch {
    signal_contract::contract_tests!(super::std_type("std.latch"));
}

mod to_events {
    signal_contract::contract_tests!(super::std_type("std.to_events"));
}

mod route {
    signal_contract::contract_tests!(super::std_type("std.route"));
}

mod random {
    signal_contract::contract_tests!(super::std_type("std.random"));
}

/// Every vector type and table (`signal_std::VECTOR_WIDTHS`), which
/// `vector_types_are_every_operation_at_every_width` checks against the
/// registry; each has its contract module below.
const VECTOR_TYPES: &[&str] = &[
    "std.pack2",
    "std.unpack2",
    "std.index2",
    "std.reduce2",
    "std.vadd2",
    "std.vmul2",
    "std.table2",
    "std.pack4",
    "std.unpack4",
    "std.index4",
    "std.reduce4",
    "std.vadd4",
    "std.vmul4",
    "std.table4",
    "std.pack8",
    "std.unpack8",
    "std.index8",
    "std.reduce8",
    "std.vadd8",
    "std.vmul8",
    "std.table8",
    "std.pack16",
    "std.unpack16",
    "std.index16",
    "std.reduce16",
    "std.vadd16",
    "std.vmul16",
    "std.table16",
    "std.pack64",
    "std.unpack64",
    "std.index64",
    "std.reduce64",
    "std.vadd64",
    "std.vmul64",
    "std.table64",
    "std.pack256",
    "std.unpack256",
    "std.index256",
    "std.reduce256",
    "std.vadd256",
    "std.vmul256",
    "std.table256",
    "std.pack1024",
    "std.unpack1024",
    "std.index1024",
    "std.reduce1024",
    "std.vadd1024",
    "std.vmul1024",
    "std.table1024",
];

#[test]
fn vector_types_are_every_operation_at_every_width() {
    let mut registry = Registry::new();
    signal_std::register(&mut registry).expect("std names are unique");
    let mut registered: Vec<&str> = registry
        .iter()
        .map(|t| t.descriptor.type_name)
        .filter(|name| {
            let op = name.trim_end_matches(|c: char| c.is_ascii_digit());
            let families = ["pack", "unpack", "index", "reduce", "vadd", "vmul", "table"];
            families.iter().any(|f| op == format!("std.{f}"))
        })
        .collect();
    let mut covered = VECTOR_TYPES.to_vec();
    registered.sort_unstable();
    covered.sort_unstable();
    assert_eq!(registered, covered);
}

mod pack2 {
    signal_contract::contract_tests!(super::std_type("std.pack2"));
}

mod unpack2 {
    signal_contract::contract_tests!(super::std_type("std.unpack2"));
}

mod index2 {
    signal_contract::contract_tests!(super::std_type("std.index2"));
}

mod reduce2 {
    signal_contract::contract_tests!(super::std_type("std.reduce2"));
}

mod vadd2 {
    signal_contract::contract_tests!(super::std_type("std.vadd2"));
}

mod vmul2 {
    signal_contract::contract_tests!(super::std_type("std.vmul2"));
}

mod table2 {
    signal_contract::contract_tests!(super::std_type("std.table2"));
}

mod pack4 {
    signal_contract::contract_tests!(super::std_type("std.pack4"));
}

mod unpack4 {
    signal_contract::contract_tests!(super::std_type("std.unpack4"));
}

mod index4 {
    signal_contract::contract_tests!(super::std_type("std.index4"));
}

mod reduce4 {
    signal_contract::contract_tests!(super::std_type("std.reduce4"));
}

mod vadd4 {
    signal_contract::contract_tests!(super::std_type("std.vadd4"));
}

mod vmul4 {
    signal_contract::contract_tests!(super::std_type("std.vmul4"));
}

mod table4 {
    signal_contract::contract_tests!(super::std_type("std.table4"));
}

mod pack8 {
    signal_contract::contract_tests!(super::std_type("std.pack8"));
}

mod unpack8 {
    signal_contract::contract_tests!(super::std_type("std.unpack8"));
}

mod index8 {
    signal_contract::contract_tests!(super::std_type("std.index8"));
}

mod reduce8 {
    signal_contract::contract_tests!(super::std_type("std.reduce8"));
}

mod vadd8 {
    signal_contract::contract_tests!(super::std_type("std.vadd8"));
}

mod vmul8 {
    signal_contract::contract_tests!(super::std_type("std.vmul8"));
}

mod table8 {
    signal_contract::contract_tests!(super::std_type("std.table8"));
}

mod pack16 {
    signal_contract::contract_tests!(super::std_type("std.pack16"));
}

mod unpack16 {
    signal_contract::contract_tests!(super::std_type("std.unpack16"));
}

mod index16 {
    signal_contract::contract_tests!(super::std_type("std.index16"));
}

mod reduce16 {
    signal_contract::contract_tests!(super::std_type("std.reduce16"));
}

mod vadd16 {
    signal_contract::contract_tests!(super::std_type("std.vadd16"));
}

mod vmul16 {
    signal_contract::contract_tests!(super::std_type("std.vmul16"));
}

mod table16 {
    signal_contract::contract_tests!(super::std_type("std.table16"));
}

mod pack64 {
    signal_contract::contract_tests!(super::std_type("std.pack64"));
}

mod unpack64 {
    signal_contract::contract_tests!(super::std_type("std.unpack64"));
}

mod index64 {
    signal_contract::contract_tests!(super::std_type("std.index64"));
}

mod reduce64 {
    signal_contract::contract_tests!(super::std_type("std.reduce64"));
}

mod vadd64 {
    signal_contract::contract_tests!(super::std_type("std.vadd64"));
}

mod vmul64 {
    signal_contract::contract_tests!(super::std_type("std.vmul64"));
}

mod table64 {
    signal_contract::contract_tests!(super::std_type("std.table64"));
}

mod pack256 {
    signal_contract::contract_tests!(super::std_type("std.pack256"));
}

mod unpack256 {
    signal_contract::contract_tests!(super::std_type("std.unpack256"));
}

mod index256 {
    signal_contract::contract_tests!(super::std_type("std.index256"));
}

mod reduce256 {
    signal_contract::contract_tests!(super::std_type("std.reduce256"));
}

mod vadd256 {
    signal_contract::contract_tests!(super::std_type("std.vadd256"));
}

mod vmul256 {
    signal_contract::contract_tests!(super::std_type("std.vmul256"));
}

mod table256 {
    signal_contract::contract_tests!(super::std_type("std.table256"));
}

mod pack1024 {
    signal_contract::contract_tests!(super::std_type("std.pack1024"));
}

mod unpack1024 {
    signal_contract::contract_tests!(super::std_type("std.unpack1024"));
}

mod index1024 {
    signal_contract::contract_tests!(super::std_type("std.index1024"));
}

mod reduce1024 {
    signal_contract::contract_tests!(super::std_type("std.reduce1024"));
}

mod vadd1024 {
    signal_contract::contract_tests!(super::std_type("std.vadd1024"));
}

mod vmul1024 {
    signal_contract::contract_tests!(super::std_type("std.vmul1024"));
}

mod table1024 {
    signal_contract::contract_tests!(super::std_type("std.table1024"));
}

mod biquad {
    signal_contract::contract_tests!(super::std_type("std.biquad"));
}

mod comb {
    signal_contract::contract_tests!(super::std_type("std.comb"));
}

mod allpass_delay {
    signal_contract::contract_tests!(super::std_type("std.allpass_delay"));
}

mod fdn_reverb {
    signal_contract::contract_tests!(super::std_type("std.fdn_reverb"));
}

mod fm_op {
    signal_contract::contract_tests!(super::std_type("std.fm_op"));
}

mod wavetable {
    signal_contract::contract_tests!(super::std_type("std.wavetable"));
}
