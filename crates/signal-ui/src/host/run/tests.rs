use signal_audio::{DeviceInfo, Direction};
use signal_core::Frame;
use signal_engine::FaultReason;

use super::device::device_changes;
use super::muted::{Muted, muted_message};

fn device(name: &str, id: &str, direction: Direction, default: bool) -> DeviceInfo {
    DeviceInfo {
        name: name.to_owned(),
        id: Some(id.to_owned()),
        direction,
        default,
        rate: Some(48_000),
        configs: Vec::new(),
    }
}

/// The owner's SSL unplugged and plugged in again: a line per device
/// name (its output and input together), and the default output moving.
#[test]
fn a_device_unplugged_and_back_is_said_once_with_the_default() {
    let ssl_out = |default| device("SSL 2+", "coreaudio:ssl", Direction::Output, default);
    let ssl_in = device("SSL 2+", "coreaudio:ssl", Direction::Input, false);
    let dell = |default| device("DELL", "coreaudio:dell", Direction::Output, default);
    let with = vec![ssl_out(true), dell(false), ssl_in];
    let without = vec![dell(true)];
    assert_eq!(
        device_changes(&with, &without),
        ["SSL 2+: gone", "the system's default output is now DELL"]
    );
    assert_eq!(
        device_changes(&without, &with),
        [
            "SSL 2+: plugged in",
            "the system's default output is now SSL 2+"
        ]
    );
    assert!(device_changes(&with, &with).is_empty());
}

fn muted(address: &str, reason: FaultReason) -> Muted {
    Muted {
        frame: Frame(7),
        address: address.to_owned(),
        reason,
        module: None,
    }
}

/// The note: the recovery said by reason; dropped log records said,
/// alone too; nothing to say without either.
#[test]
fn the_muted_note_says_how_and_whether_the_list_is_whole() {
    assert_eq!(muted_message(&[], false), None);
    let lost = muted_message(&[], true).unwrap();
    assert!(lost.starts_with("Some log records were dropped"), "{lost}");
    let magnitude = muted_message(&[muted("/a", FaultReason::Magnitude)], false).unwrap();
    assert!(
        magnitude.contains("with its values back in range"),
        "{magnitude}"
    );
    let panic = muted("/b", FaultReason::Panic).message();
    assert!(
        panic.contains("its call panicked") && panic.contains("broke the module contract"),
        "{panic}"
    );
    assert!(!panic.contains("values back in range"), "{panic}");
    let overflow = muted("/c", FaultReason::EventOverflow).message();
    assert!(
        overflow.contains("with fewer events reaching it"),
        "{overflow}"
    );
    let both = muted_message(&[muted("/a", FaultReason::NonFinite)], true).unwrap();
    assert!(
        both.starts_with("/a was muted at frame 7")
            && both.ends_with("an instance the fault guard muted may be missing here"),
        "{both}"
    );
}
