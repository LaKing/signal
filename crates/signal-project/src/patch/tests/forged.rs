//! Edits no client should send, refused.

use super::{HEAD, INST, MULTI, add, ctx, read, remove};
use crate::patch::*;

fn forged_with(edits: &mut Vec<Edit>, t: &str, text: &str) {
    let p = t.find(text).unwrap();
    let at = anchor(t, &map(t, &Scheme::LEVEL).unwrap(), p).unwrap();
    edits.push(Edit::Delete {
        at,
        text: text.to_owned(),
    });
}

/// auditor-1-004: an op that carries edits may change nothing but what a
/// forward op changes; the kick lfo comment deleted beside a genuine edit
/// passes the gap checks and is refused by the forward-pair rule.
#[test]
fn forged_edits_are_refused() {
    let kick = read("projects/kick/project.toml");
    let lfo = "# 1/29.1 Hz: one cycle every 29.1 s.\n";
    let refused = |text: &str, op: Op| {
        let error = apply(text, None, &[op], &ctx("")).unwrap_err();
        assert_eq!(error.code, "bad-value", "{error}");
        error.message
    };
    // instance.add svf, sent as edits, with the deletion.
    let added = apply(&kick, None, &[add("svf", "std.svf")], &ctx("")).unwrap();
    let undone = apply(&added.text, None, &added.inverse, &ctx("")).unwrap();
    let Op::InstanceAdd {
        edits: Some(mut edits),
        ..
    } = undone.inverse[0].clone()
    else {
        panic!("{:?}", undone.inverse);
    };
    let mut probe = kick.clone();
    run_checked(&mut probe, &Scheme::LEVEL, &edits).unwrap();
    forged_with(&mut edits, &probe, lfo);
    let mut forged = add("svf", "std.svf");
    if let Op::InstanceAdd { edits: e, .. } = &mut forged {
        *e = Some(edits);
    }
    assert!(refused(&kick, forged).contains("not instance.add"));
    // The undo of instance.remove accent, with the deletion.
    let removed = apply(&kick, None, &[remove("accent")], &ctx("")).unwrap();
    let Op::InstanceAdd {
        edits: Some(mut edits),
        ..
    } = removed.inverse[0].clone()
    else {
        panic!();
    };
    let mut probe = removed.text.clone();
    run_checked(&mut probe, &Scheme::LEVEL, &edits).unwrap();
    forged_with(&mut edits, &probe, lfo);
    let mut forged = removed.inverse[0].clone();
    if let Op::InstanceAdd { edits: e, .. } = &mut forged {
        *e = Some(edits);
    }
    assert!(refused(&removed.text, forged).contains("not instance.add"));
    // A delete crossing a connection; a cut reaching into the next instance;
    // an insert inside an entry; bytes that differ.
    let m = map(&kick, &Scheme::LEVEL).unwrap();
    let crossing = kick[m.conns[0].range.end..m.conns[1].range.start + 5].to_owned();
    let with = |edits: Vec<Edit>| Op::ConnectionRemove {
        from: "transport.beat".into(),
        to: "drums.trigger".into(),
        edits: Some(edits),
    };
    let delete = Edit::Delete {
        at: Pos {
            item: Item::Connection(0),
            offset: 0,
        },
        text: crossing,
    };
    assert!(refused(&kick, with(vec![delete])).contains("crosses an entry"));
    let lfo_end = m
        .entries
        .iter()
        .find(|e| e.name == "lfo")
        .unwrap()
        .range
        .end;
    let accent = m
        .entries
        .iter()
        .find(|e| e.name == "accent")
        .unwrap()
        .range
        .start;
    let cut = Edit::Cut {
        item: Item::Instance("lfo".into(), 0),
        before: String::new(),
        after: kick[lfo_end..accent + 3].to_owned(),
        entry: None,
    };
    let op = Op::InstanceRemove {
        name: "lfo".into(),
        edits: Some(vec![cut]),
        layout: None,
    };
    assert!(refused(&kick, op).contains("another entry"));
    let inside = Edit::Insert {
        at: Pos {
            item: Item::Connection(0),
            offset: 0,
        },
        text: "x".into(),
    };
    let op = Op::InstanceAdd {
        name: "svf".into(),
        module: "std.svf".into(),
        params: BTreeMap::new(),
        x: None,
        y: None,
        edits: Some(vec![
            Edit::Insert {
                at: Pos {
                    item: Item::Instance("lfo".into(), 0),
                    offset: 0,
                },
                text: "!".into(),
            },
            inside,
        ]),
        layout: None,
    };
    refused(&kick, op);
    let differ = Edit::Delete {
        at: Pos {
            item: Item::File,
            offset: 0,
        },
        text: "# not the first line\n".into(),
    };
    assert!(refused(&kick, with(vec![differ])).contains("differ"));
}

/// Layout edits are bound the same way: exactly the op's instance's
/// position at the op's level.
#[test]
fn layout_edits_touching_another_position_are_refused() {
    let text = format!("{HEAD}{INST}{MULTI}");
    let file = "[top]\na = { x = 1, y = 2 }\nb = { x = 3, y = 4 }\n";
    let removed = apply(&text, Some(file), &[remove("a")], &ctx("")).unwrap();
    let Op::InstanceAdd {
        layout: Some(layout),
        edits,
        ..
    } = removed.inverse[0].clone()
    else {
        panic!();
    };
    // The genuine undo, plus b's position deleted.
    let mut probe = removed.positions.clone().unwrap();
    let mut forged = layout.clone();
    run_checked(&mut probe, &positions_scheme(""), &forged.edits).unwrap();
    let p = probe.find("b = { x = 3, y = 4 }\n").unwrap();
    let at = anchor(&probe, &map(&probe, &positions_scheme("")).unwrap(), p).unwrap_or(Pos {
        item: Item::Instance("a".into(), 0),
        offset: 1,
    });
    forged.edits.push(Edit::Delete {
        at,
        text: "b = { x = 3, y = 4 }\n".into(),
    });
    let op = Op::InstanceAdd {
        name: "a".into(),
        module: "std.lfo".into(),
        params: BTreeMap::new(),
        x: Some(1.0),
        y: Some(2.0),
        edits,
        layout: Some(forged),
    };
    let error = apply(&removed.text, removed.positions.as_deref(), &[op], &ctx("")).unwrap_err();
    assert_eq!(error.code, "bad-value", "{error}");
    // `created` keeps a file that still holds text.
    let added = apply(
        &text,
        Some(file),
        &[Op::InstanceAdd {
            name: "svf".into(),
            module: "std.svf".into(),
            params: BTreeMap::new(),
            x: Some(0.0),
            y: Some(0.0),
            edits: None,
            layout: None,
        }],
        &ctx(""),
    )
    .unwrap();
    let mut inverse = added.inverse.clone();
    if let Op::InstanceRemove {
        layout: Some(l), ..
    } = &mut inverse[0]
    {
        l.created = true;
    }
    let undone = apply(&added.text, added.positions.as_deref(), &inverse, &ctx("")).unwrap();
    assert_eq!(undone.positions.as_deref(), Some(file));
}

/// auditor-1-006 / auditor-2: malformed untrusted offsets and ranges (a
/// position inside a multi-byte character, an offset that overflows, a range
/// past either end) are refused with bad-value, never a panic.
#[test]
fn malformed_offsets_are_refused_never_a_panic() {
    let kick = read("projects/kick/project.toml");
    let text = format!("# é\n{kick}");
    let refuse = |op: Op| {
        let error = apply(&text, None, &[op], &ctx("")).unwrap_err();
        assert_eq!(error.code, "bad-value", "{error}");
    };
    let add_with = |edits: Vec<Edit>| Op::InstanceAdd {
        name: "svf".into(),
        module: "std.svf".into(),
        params: BTreeMap::new(),
        x: None,
        y: None,
        edits: Some(edits),
        layout: None,
    };
    let lfo = || Item::Instance("lfo".into(), 0);
    let at = |item: Item, offset: usize| Pos { item, offset };
    // An insert at byte 3 splits é.
    refuse(add_with(vec![Edit::Insert {
        at: at(Item::File, 3),
        text: "x".into(),
    }]));
    // Offsets that overflow.
    refuse(add_with(vec![Edit::Insert {
        at: at(lfo(), usize::MAX),
        text: "x".into(),
    }]));
    refuse(add_with(vec![Edit::Delete {
        at: at(lfo(), usize::MAX),
        text: "x".into(),
    }]));
    // A delete starting on ± (kick's "decay 420 ms ± 120 ms") whose one byte ends inside it.
    let p = text.find('±').unwrap();
    let m = map(&text, &Scheme::LEVEL).unwrap();
    let on = anchor(&text, &m, p).unwrap();
    refuse(add_with(vec![Edit::Delete {
        at: on.clone(),
        text: "x".into(),
    }]));
    // A delete starting inside ±.
    refuse(add_with(vec![Edit::Delete {
        at: Pos {
            offset: on.offset + 1,
            ..on
        },
        text: "x".into(),
    }]));
    // A delete past the end; a cut whose before reaches before the file.
    refuse(add_with(vec![Edit::Delete {
        at: at(Item::File, text.len() - 1),
        text: "xx".into(),
    }]));
    refuse(Op::InstanceRemove {
        name: "lfo".into(),
        edits: Some(vec![Edit::Cut {
            item: lfo(),
            before: "x".repeat(text.len() + 1),
            after: String::new(),
            entry: None,
        }]),
        layout: None,
    });
    refuse(Op::InstanceRemove {
        name: "lfo".into(),
        edits: Some(vec![Edit::Cut {
            item: lfo(),
            before: String::new(),
            after: "x".repeat(text.len()),
            entry: None,
        }]),
        layout: None,
    });
    // Items: a piece number reads back, a bad one is refused.
    assert!("instance:a#x".parse::<Item>().is_err());
    assert_eq!(
        "instance:a#2".parse::<Item>().unwrap(),
        Item::Instance("a".into(), 2)
    );
    assert_eq!(Item::Instance("a".into(), 0).to_string(), "instance:a");
}
