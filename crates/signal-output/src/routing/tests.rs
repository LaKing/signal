use std::collections::BTreeMap;

use super::{
    CaptureSide, Captured, Heard, MAIN, Placement, PlaySide, Prefer, RoleBinding, SecondaryRoute,
    SoundSystem, route, route_captures,
};

fn side(address: &str, role: &str, width: usize) -> PlaySide {
    PlaySide {
        address: address.parse().unwrap(),
        role: role.to_owned(),
        width,
        ports: Vec::new(),
    }
}

fn system(roles: &[(&str, RoleBinding)]) -> SoundSystem {
    SoundSystem {
        roles: roles
            .iter()
            .map(|(r, b)| ((*r).to_owned(), b.clone()))
            .collect(),
    }
}

/// The owner's case: `main` on the SSL 2+'s Out 1–2, `cue` on Out 3–4.
#[test]
fn main_and_cue_play_on_every_channel_of_the_clock_device() {
    let sides = [side("/out", MAIN, 2), side("/cue", "cue", 2)];
    let system = system(&[("cue", RoleBinding::clock(vec![3, 4]))]);
    let routing = route(&sides, &system, Some(4));
    assert_eq!(routing.notices, Vec::<String>::new());
    // Canonical order: role name, so `cue` before `main`.
    let roles: Vec<&str> = routing.sides.iter().map(|s| s.role.as_str()).collect();
    assert_eq!(roles, ["cue", "main"]);
    assert_eq!(routing.targets(), [Some(2), Some(3), Some(0), Some(1)]);
    assert_eq!(routing.width(), 4);
    assert_eq!(routing.device_width(), 4);
}

/// One `std.audio_out` and no Setup: today's identity map.
#[test]
fn a_lone_main_plays_on_channels_1_to_its_width() {
    let routing = route(&[side("/out", MAIN, 2)], &SoundSystem::default(), Some(2));
    assert_eq!(routing.targets(), [Some(0), Some(1)]);
    assert!(routing.notices.is_empty());
}

#[test]
fn an_unknown_role_is_not_heard_and_never_falls_back_to_main() {
    let sides = [side("/out", MAIN, 2), side("/click", "click", 1)];
    let routing = route(&sides, &SoundSystem::default(), Some(4));
    assert_eq!(routing.targets(), [None, Some(0), Some(1)]);
    assert_eq!(routing.sides[0].heard, Heard::Unrouted);
    assert_eq!(
        routing.notices,
        ["click (/click): not heard on this machine (nothing binds it: [play.click] in the Setup)"]
    );
}

#[test]
fn a_project_without_main_plays_its_first_role_as_main() {
    let sides = [side("/b", "stems", 2), side("/a", "monitor", 2)];
    let routing = route(&sides, &SoundSystem::default(), Some(2));
    assert_eq!(routing.sides[0].role, "monitor");
    assert_eq!(routing.sides[0].played_as, MAIN);
    assert_eq!(routing.targets(), [Some(0), Some(1), None, None]);
    assert_eq!(routing.notices.len(), 2);
}

/// ADR 0038 §4: the later in canonical order is refused there.
#[test]
fn two_roles_on_one_channel_are_never_summed() {
    let sides = [side("/out", MAIN, 2), side("/mon", "monitor", 2)];
    let system = system(&[("monitor", RoleBinding::clock(vec![2, 3]))]);
    let routing = route(&sides, &system, Some(4));
    // `main` < `monitor`: main takes 1 and 2, monitor keeps only 3.
    assert_eq!(routing.targets(), [Some(0), Some(1), None, Some(2)]);
    assert_eq!(
        routing.notices,
        [
            "monitor (/mon): device channel 2 already plays `main`; two roles on one channel are never summed, so it is not heard there"
        ]
    );
}

#[test]
fn another_clock_is_adapted_and_a_missing_device_is_not_heard() {
    let sides = [
        side("/out", MAIN, 2),
        side("/a", "alt", 2),
        side("/z", "zone", 2),
    ];
    let system = system(&[
        (
            "alt",
            RoleBinding {
                placement: Placement::Other("Fireface".to_owned()),
                channels: vec![1, 2],
                ..RoleBinding::clock(Vec::new())
            },
        ),
        (
            "zone",
            RoleBinding {
                placement: Placement::Missing("BlackHole".to_owned(), "not found".to_owned()),
                channels: vec![1, 2],
                ..RoleBinding::clock(Vec::new())
            },
        ),
    ]);
    let routing = route(&sides, &system, Some(2));
    assert_eq!(
        routing.sides[0].heard,
        Heard::Adapted("Fireface".to_owned())
    );
    assert_eq!(
        routing.sides[2].heard,
        Heard::Missing("BlackHole".to_owned())
    );
    // The clock device's table leaves the adapted side out.
    assert_eq!(
        routing.targets(),
        [None, None, Some(0), Some(1), None, None]
    );
    assert_eq!(
        routing.secondaries(),
        [SecondaryRoute {
            device: "Fireface".to_owned(),
            roles: vec!["alt".to_owned()],
            sources: vec![0, 1],
            targets: vec![0, 1],
        }]
    );
    assert_eq!(routing.notices.len(), 1, "{:?}", routing.notices);
}

/// Channels are taken per device: `main` on the clock's 1–2 and `alt`
/// on another device's 1–2 are four channels, and the clock device's
/// range does not limit the other's.
#[test]
fn channels_are_per_device() {
    let sides = [
        side("/out", MAIN, 2),
        side("/a", "alt", 2),
        side("/b", "bus", 2),
    ];
    let other = |channels| RoleBinding {
        placement: Placement::Other("Speakers".to_owned()),
        channels,
        ..RoleBinding::clock(Vec::new())
    };
    let system = system(&[("alt", other(vec![1, 2])), ("bus", other(vec![2, 6]))]);
    let routing = route(&sides, &system, Some(2));
    assert_eq!(
        routing.targets(),
        [None, None, None, None, Some(0), Some(1)]
    );
    let secondaries = routing.secondaries();
    assert_eq!(secondaries.len(), 1);
    assert_eq!(secondaries[0].roles, ["alt", "bus"]);
    // `bus`'s channel 2 is `alt`'s on that device: refused there.
    assert_eq!(secondaries[0].sources, [0, 1, 3]);
    assert_eq!(secondaries[0].targets, [0, 1, 5]);
    assert_eq!(secondaries[0].device_width(), 6);
    assert_eq!(
        routing.notices,
        [
            "bus (/b): device channel 2 already plays `alt`; two roles on one channel are never summed, so it is not heard there"
        ]
    );
}

#[test]
fn channels_out_of_range_or_of_another_layout_are_reported() {
    let sides = [side("/out", MAIN, 2), side("/cue", "cue", 2)];
    let one = system(&[("cue", RoleBinding::clock(vec![5]))]);
    let routing = route(&sides, &one, Some(4));
    // A one-channel binding is mono (ADR 0038 §4): the stereo cue folds to it.
    assert_eq!(routing.targets(), [None, Some(0), Some(1)]);
    assert_eq!(routing.notices.len(), 2, "{:?}", routing.notices);
    assert_eq!(routing.notices[0], "cue (/cue): stereo → mono (ITU)");
    assert!(routing.notices[1].contains("device channel 5 does not exist (the device has 4)"));
    // A binding of no layout's width plays by position.
    let three = system(&[("cue", RoleBinding::clock(vec![3, 4, 5]))]);
    let routing = route(&sides, &three, Some(8));
    assert_eq!(routing.targets(), [Some(2), Some(3), Some(0), Some(1)]);
    assert!(
        routing.notices[0].contains("played by position"),
        "{:?}",
        routing.notices
    );
}

fn capture(address: &str, role: &str, width: usize) -> CaptureSide {
    CaptureSide {
        address: address.parse().unwrap(),
        role: role.to_owned(),
        width,
    }
}

/// ADR 0038 §4: a capture role the machine binds reads its device's
/// channels; an unknown one falls back to main's, with a notice;
/// without any binding main is the default input's 1 to its width.
#[test]
fn capture_roles_route_to_their_inputs_or_fall_back_to_main() {
    let sides = [capture("/mic", "voice", 1), capture("/room", MAIN, 2)];
    let bindings: BTreeMap<String, (Option<String>, Vec<u16>)> =
        [("voice".to_owned(), (Some("AT2020USB+".to_owned()), vec![1]))].into();
    let (routed, notices) = route_captures(&sides, &bindings, Some("SSL 2+"));
    assert!(notices.is_empty(), "{notices:?}");
    // Canonical order: `main` < `voice`.
    assert_eq!(routed[0].role, MAIN);
    assert_eq!(routed[0].from, Captured::Device("SSL 2+".to_owned()));
    assert_eq!(routed[0].channels, [Some(1), Some(2)]);
    assert_eq!(routed[1].from, Captured::Device("AT2020USB+".to_owned()));
    assert_eq!(routed[1].channels, [Some(1)]);

    let (routed, notices) = route_captures(
        &[capture("/mic", "voice", 1)],
        &BTreeMap::new(),
        Some("SSL 2+"),
    );
    assert_eq!(routed[0].captured_as, MAIN);
    assert_eq!(routed[0].from, Captured::Device("SSL 2+".to_owned()));
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("captures main's input"));

    let (routed, notices) = route_captures(&[capture("/mic", MAIN, 2)], &BTreeMap::new(), None);
    assert!(matches!(routed[0].from, Captured::Silent(_)));
    assert_eq!(notices, ["main (/mic): no input device here; it reads 0"]);
}

/// The same project and sound system route the same whatever order the
/// plan lists its sinks in.
#[test]
fn the_order_is_canonical() {
    let a = [side("/out", MAIN, 2), side("/cue", "cue", 2)];
    let b = [side("/cue", "cue", 2), side("/out", MAIN, 2)];
    let system = system(&[("cue", RoleBinding::clock(vec![3, 4]))]);
    assert_eq!(route(&a, &system, None), route(&b, &system, None));
}

/// ADR 0038 §4, §5: a 5.1 main on a fresh machine is stereo on 1–2,
/// folded by BS.775 (its frame is the conversion's two channels); on a
/// 5.1 binding it plays as it is; a binding's `layout` overrides its
/// count; a one-channel device's main is mono.
#[test]
fn a_surround_main_folds_to_the_machine_s_layout() {
    let sides = [side("/room", MAIN, 6)];
    let routing = route(&sides, &SoundSystem::default(), Some(2));
    assert_eq!(routing.width(), 2);
    assert_eq!(routing.targets(), [Some(0), Some(1)]);
    assert_eq!(
        routing.sides[0].mix.as_ref().unwrap().label,
        "5.1 → stereo (ITU, LFE off)"
    );
    assert_eq!(
        routing.notices,
        ["main (/room): 5.1 → stereo (ITU, LFE off)"]
    );
    let wide = system(&[(MAIN, RoleBinding::clock(vec![1, 2, 3, 4, 5, 6]))]);
    let routing = route(&sides, &wide, Some(8));
    assert!(routing.sides[0].mix.is_none() && routing.notices.is_empty());
    assert_eq!(routing.width(), 6);
    let mut quad = RoleBinding::clock(vec![1, 2, 3, 4, 5, 6]);
    quad.layout = Some("quad".to_owned());
    let routing = route(&sides, &system(&[(MAIN, quad)]), Some(8));
    assert!(
        routing
            .notices
            .iter()
            .any(|n| n.contains("played by position")),
        "{:?}",
        routing.notices
    );
    let routing = route(&[side("/out", MAIN, 2)], &SoundSystem::default(), Some(1));
    assert_eq!(routing.targets(), [Some(0)]);
    assert_eq!(routing.sides[0].mix.as_ref().unwrap().to, "mono");
}

/// ADR 0038 §5.4: a stereo machine plays the author's stereo version of
/// a 5.1 `main`; a 5.1 machine plays the 5.1 version; `prefer =
/// "adapter"` plays the largest, converted; a machine of a layout no
/// version has plays the largest, converted. The other versions are in
/// the frame, heard nowhere.
#[test]
fn the_author_s_version_of_a_role_plays_where_it_fits() {
    let sides = [side("/surround", MAIN, 6), side("/fold", MAIN, 2)];
    let routing = route(&sides, &SoundSystem::default(), Some(2));
    let fold = routing.side(&"/fold".parse().unwrap()).unwrap();
    let surround = routing.side(&"/surround".parse().unwrap()).unwrap();
    assert_eq!(fold.channels, [Some(1), Some(2)]);
    assert!(fold.mix.is_none());
    assert_eq!(surround.heard, Heard::Version("/fold".parse().unwrap()));
    assert_eq!(routing.width(), 8);
    assert_eq!(
        routing.targets(),
        [Some(0), Some(1), None, None, None, None, None, None]
    );
    assert_eq!(
        routing.notices,
        [
            "main (/fold): 5.1 → stereo (author's stereo version)",
            "main (/surround): the author's stereo version of `main` (/fold) plays; \
                 computed, not heard",
        ]
    );

    let wide = system(&[(MAIN, RoleBinding::clock(vec![1, 2, 3, 4, 5, 6]))]);
    let routing = route(&sides, &wide, Some(6));
    let surround = routing.side(&"/surround".parse().unwrap()).unwrap();
    assert_eq!(surround.heard, Heard::Clock);
    assert!(surround.mix.is_none());
    assert_eq!(
        routing.notices,
        ["main (/fold): the 5.1 version of `main` (/surround) plays; computed, not heard"]
    );

    let mut adapter = RoleBinding::clock(vec![1, 2]);
    adapter.prefer = Prefer::Adapter;
    let routing = route(&sides, &system(&[(MAIN, adapter)]), Some(2));
    let surround = routing.side(&"/surround".parse().unwrap()).unwrap();
    assert_eq!(surround.channels, [Some(1), Some(2)]);
    assert_eq!(
        surround.mix.as_ref().unwrap().label,
        "5.1 → stereo (ITU, LFE off)"
    );
    assert_eq!(
        routing.side(&"/fold".parse().unwrap()).unwrap().heard,
        Heard::Version("/surround".parse().unwrap())
    );

    let routing = route(&sides, &SoundSystem::default(), Some(1));
    let surround = routing.side(&"/surround".parse().unwrap()).unwrap();
    assert_eq!(surround.mix.as_ref().unwrap().to, "mono");
    assert_eq!(surround.channels, [Some(1)]);
}

/// Without `main`, the first role's versions play as main: one of them.
#[test]
fn a_stand_in_main_plays_one_version() {
    let sides = [
        side("/a", "cue", 6),
        side("/b", "cue", 2),
        side("/z", "zone", 2),
    ];
    let routing = route(&sides, &SoundSystem::default(), Some(2));
    let b = routing.side(&"/b".parse().unwrap()).unwrap();
    assert_eq!(
        (b.played_as.as_str(), b.channels.as_slice()),
        (MAIN, &[Some(1), Some(2)][..])
    );
    assert_eq!(
        routing.side(&"/a".parse().unwrap()).unwrap().heard,
        Heard::Version("/b".parse().unwrap())
    );
    assert_eq!(
        routing.side(&"/z".parse().unwrap()).unwrap().heard,
        Heard::Unrouted
    );
    assert_eq!(
        routing
            .notices
            .iter()
            .filter(|n| n.contains("plays as main"))
            .count(),
        1
    );
}
