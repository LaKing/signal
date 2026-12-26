use super::rewrite::rewrite_bindings;
use super::scan::{decode, elements};
use crate::entities::ENTITIES;

#[test]
fn the_scanner_finds_signal_tags_and_their_attribute_offsets() {
    let text = "<!doctype html>\n<!-- <signal-knob bind=\"/x.y\"> -->\n<p>a < b</p>\n\
                    <script>const t = '<signal-fader bind=\"/no\">';</script>\n\
                    <SIGNAL-KNOB  bind = '/a.freq'  label=decay bipolar></signal-knob>\n\
                    <signal-xy bind=\"/a.freq, /b.freq\"/>";
    let found = elements(text);
    assert_eq!(found.len(), 2, "{found:?}");
    let knob = &found[0];
    assert_eq!(knob.name, "signal-knob");
    let (value, at) = knob.attribute("bind").unwrap().value.clone().unwrap();
    assert_eq!(value, "/a.freq");
    assert_eq!(&text[at..at + 7], "/a.freq");
    assert_eq!(
        knob.attribute("label").unwrap().value.as_ref().unwrap().0,
        "decay"
    );
    assert_eq!(knob.attribute("bipolar").unwrap().value, None);
    let xy = &found[1];
    let addresses = xy.addresses();
    assert_eq!(
        addresses.iter().map(|a| a.0).collect::<Vec<_>>(),
        ["/a.freq", "/b.freq"]
    );
    for (address, at) in addresses {
        assert_eq!(&text[at..at + address.len()], address);
    }
}

#[test]
fn an_unclosed_tag_or_comment_ends_the_scan_without_panicking() {
    for text in [
        "<signal-knob bind=\"/a",
        "<!-- <signal-knob",
        "<signal-",
        "<",
        "<a b='",
    ] {
        let _ = elements(text);
    }
    assert_eq!(elements("<signal-knob bind=/a.b").len(), 1);
}

/// auditor-1-004: a bind is read as the browser decodes it; each address
/// keeps its position in the source.
#[test]
fn character_references_are_decoded_and_addresses_keep_their_source_offsets() {
    let text = "<signal-xy bind=\"&#x2F;a&period;freq&Tab;/b&#46freq &bogus;\">";
    let xy = &elements(text)[0];
    let (value, _) = xy.attribute("bind").unwrap().value.clone().unwrap();
    assert_eq!(value, "/a.freq\t/b.freq &bogus;");
    let addresses = xy.addresses();
    assert_eq!(
        addresses.iter().map(|a| a.0).collect::<Vec<_>>(),
        ["/a.freq", "/b.freq", "&bogus;"]
    );
    assert_eq!(
        &text[addresses[0].1..],
        &text[text.find("&#x2F;").unwrap()..]
    );
    assert_eq!(&text[addresses[1].1..addresses[1].1 + 2], "/b");
    assert_eq!(&text[addresses[2].1..addresses[2].1 + 7], "&bogus;");
    assert_eq!(decode("&#0;&#x110000;", 0).0, "\u{fffd}\u{fffd}");
}

/// The whole WHATWG table, and its attribute-value rule for legacy names
/// without `;`, as a browser applies them.
#[test]
fn named_references_follow_the_html_table_and_attribute_rules() {
    let decoded = |raw: &str| decode(raw, 0).0;
    // auditor-1-004's reproducer, and another name no whitelist had.
    assert_eq!(decoded("/filter.cutoff&UnderBar;hz"), "/filter.cutoff_hz");
    assert_eq!(decoded("&sol;out&period;gain&excl;&fjlig;"), "/out.gain!fj");
    // A legacy name without `;`: decoded at the end or before another
    // character, left as written before `=` or an ASCII letter or digit.
    assert_eq!(decoded("a&amp b"), "a& b");
    assert_eq!(decoded("&amp"), "&");
    assert_eq!(decoded("&ampx"), "&ampx");
    assert_eq!(decoded("&amp1"), "&amp1");
    assert_eq!(decoded("&amp="), "&amp=");
    assert_eq!(decoded("&notit;"), "&notit;");
    assert_eq!(decoded("&noti"), "&noti");
    assert_eq!(decoded("&not-"), "¬-");
    // A name with `;` is decoded whatever follows; the longest name wins.
    assert_eq!(decoded("&amp;x"), "&x");
    assert_eq!(decoded("&notin;"), "∉");
    // Not a name in the table: kept.
    assert_eq!(decoded("&UnderBarx;"), "&UnderBarx;");
    // Numeric references in 0x80–0x9F are read as windows-1252.
    assert_eq!(decoded("&#x80;&#150;"), "€–");
    // The table is sorted, for the binary search.
    assert!(
        ENTITIES
            .windows(2)
            .all(|w| w[0].0.as_bytes() < w[1].0.as_bytes())
    );
    assert_eq!(ENTITIES.len(), 2231);
    // The auditor's binding passes the check's parse: positions stay the source's.
    let text = "<signal-xy bind=\"/filter.cutoff&UnderBar;hz /filter.q\">";
    let found = elements(text);
    let addresses = found[0].addresses();
    assert_eq!(addresses[0].0, "/filter.cutoff_hz");
    assert_eq!(addresses[1].0, "/filter.q");
    assert_eq!(&text[addresses[1].1..addresses[1].1 + 9], "/filter.q");
}

#[test]
fn a_rename_reaches_playheads_and_auditions_too() {
    let text = "<signal-step-grid bind=\"/seq.x\" step-bind=\"/deck.pos\"></signal-step-grid>\n\
                    <signal-piano-roll position-bind=\"/deck.pos\" audition=\"/deck.play\"></signal-piano-roll>\n\
                    <signal-piano-roll audition=\"none\"></signal-piano-roll>";
    let renames = [
        ("/deck.pos".to_owned(), "/deck.position".to_owned()),
        ("/deck.play".to_owned(), "/deck.keys".to_owned()),
    ];
    let new = rewrite_bindings(text, &renames).unwrap();
    assert_eq!(new.matches("/deck.position").count(), 2, "{new}");
    assert!(
        new.contains("audition=\"/deck.keys\"") && new.contains("audition=\"none\""),
        "{new}"
    );
}
