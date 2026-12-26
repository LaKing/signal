//! `send_prepared`'s refusals, with a stand-in sender that refuses its
//! `fail_at`-th command: before the first swap nothing is left behind,
//! after it the edit is `unfinished` and what plays is returned.

use signal_core::Frame;
use signal_engine::Stamp;

use super::Applied;
use super::swaps::{Sender, Sent, Step, send_prepared};

use signal_core::{EventPayload, InstanceAddress};
use signal_engine::ControlError;

#[derive(Default)]
struct Fake {
    fail_at: usize,
    failed: bool,
    sent: Vec<String>,
}

impl Fake {
    fn send(&mut self, what: String) -> Sent {
        if self.sent.len() + 1 == self.fail_at && !self.failed {
            self.failed = true;
            return Err(ControlError::Desynchronised);
        }
        self.sent.push(what);
        Ok(())
    }
}

impl Sender for Fake {
    type Ready = &'static str;
    fn suspend(&mut self, address: InstanceAddress, stamp: Stamp) -> Sent {
        self.send(format!("suspend {address} {stamp:?}"))
    }
    fn resume(&mut self, address: InstanceAddress, stamp: Stamp) -> Sent {
        self.send(format!("resume {address} {stamp:?}"))
    }
    fn swap(&mut self, ready: &'static str, stamp: Stamp) -> Sent {
        self.send(format!("swap {ready} {stamp:?}"))
    }
    fn event(&mut self, change: crate::ParameterChange, stamp: Stamp) -> Sent {
        self.send(format!("set {} {stamp:?}", change.port))
    }
    fn removal_swap_frame(&self, suspend: Frame) -> Frame {
        Frame(suspend.0 + 240)
    }
}

/// A Replace: `/x` removed, the unload with one set, the load with one.
fn replace() -> Vec<((Step<&'static str>, &'static str), u64)> {
    let set = |port: &str| crate::ParameterChange {
        port: port.parse().unwrap(),
        payload: EventPayload::Set(1.0),
    };
    vec![
        (
            (
                Step {
                    project: "empty",
                    removed: vec!["/x".parse().unwrap()],
                    sets: vec![set("/a.p")],
                },
                "unload",
            ),
            1,
        ),
        (
            (
                Step {
                    project: "loaded",
                    removed: Vec::new(),
                    sets: vec![set("/b.p")],
                },
                "load",
            ),
            2,
        ),
    ]
}

/// Runs the Replace with the `fail_at`-th command refused: the result,
/// what `Applied` says, the commands sent and how many swaps were
/// unsent.
fn run(fail_at: usize) -> (Result<&'static str, String>, Applied, Vec<String>, usize) {
    let mut fake = Fake {
        fail_at,
        ..Fake::default()
    };
    let mut unsent = 0;
    let mut applied = Applied::default();
    let result = send_prepared(
        &mut fake,
        &mut |n| unsent += n,
        Frame(1000),
        replace(),
        &mut applied,
    )
    .map_err(|e| e.to_string());
    (result, applied, fake.sent, unsent)
}

#[test]
fn everything_sent_plays_the_load() {
    let (result, applied, sent, unsent) = run(0);
    assert_eq!(result, Ok("loaded"));
    assert_eq!(
        sent,
        [
            "suspend /x At(Frame(1000))",
            "swap unload At(Frame(1240))",
            "set /a.p At(Frame(1240))",
            "swap load At(Frame(1241))",
            "set /b.p At(Frame(1241))",
        ]
    );
    assert_eq!((applied.swap, applied.load_swap), (Some(1), Some(2)));
    assert!(!applied.unfinished);
    assert_eq!(unsent, 0);
}

#[test]
fn a_refusal_before_the_first_swap_leaves_nothing_behind() {
    // The unload swap refused: the suspend is resumed, both unsent.
    let (result, applied, sent, unsent) = run(2);
    assert!(result.is_err());
    assert_eq!(
        sent,
        ["suspend /x At(Frame(1000))", "resume /x At(Frame(1001))"]
    );
    assert_eq!(unsent, 2);
    assert_eq!(applied.swap, None);
}

#[test]
fn a_refusal_after_the_unload_plays_the_unload_unfinished() {
    // The unload's set refused: the unload plays, the load is unsent.
    let (result, applied, sent, unsent) = run(3);
    assert_eq!(result, Ok("empty"));
    assert_eq!(sent.len(), 2);
    assert_eq!(unsent, 1);
    assert!(applied.unfinished);
    assert_eq!((applied.swap, applied.load_swap), (Some(1), None));
    // The load swap refused: the same.
    let (result, applied, _, unsent) = run(4);
    assert_eq!(result, Ok("empty"));
    assert_eq!(unsent, 1);
    assert!(applied.unfinished);
    let shown = Applied {
        replaced: 1,
        ..applied
    }
    .to_string();
    assert!(shown.contains("the slot plays empty"), "{shown}");
    // The load's set refused: the load plays, nothing left to unsend.
    let (result, applied, _, unsent) = run(5);
    assert_eq!(result, Ok("loaded"));
    assert_eq!(unsent, 0);
    assert!(applied.unfinished);
    assert_eq!(applied.load_swap, Some(2));
}
