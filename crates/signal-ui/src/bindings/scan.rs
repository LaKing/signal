//! A panel's HTML scanned for its elements, as a browser reads it.

use super::{Attribute, Element, PANEL_ELEMENT};
use crate::entities::ENTITIES;

/// The `signal-*` start tags of an HTML text, in source order.
pub fn elements(text: &str) -> Vec<Element> {
    let mut found = Vec::new();
    scan(text, |tag| {
        if let Tag::Start {
            name,
            offset,
            attributes,
            ..
        } = tag
            && name.starts_with("signal-")
        {
            found.push(Element {
                name,
                offset,
                attributes,
            });
        }
    });
    found
}

/// A tag the scanner meets outside comments and raw text.
pub(crate) enum Tag {
    /// A start tag: its name (lower case), the offset of its `<`, its
    /// attributes, and the offset after its `>`.
    Start {
        name: String,
        offset: usize,
        attributes: Vec<Attribute>,
        end: usize,
    },
    /// An end tag: its name (lower case) and the offset of its `<`.
    End { name: String, offset: usize },
}

/// Every start and end tag of an HTML text in source order, skipping
/// comments and the content of `script`, `style`, `textarea` and `title`.
pub(crate) fn scan(text: &str, mut on: impl FnMut(Tag)) {
    let bytes = text.as_bytes();
    let mut at = 0;
    let name_at = |from: usize| {
        let len = text
            .get(from..)
            .unwrap_or("")
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
            .count();
        (len > 0 && bytes.get(from).is_some_and(u8::is_ascii_alphabetic)).then(|| {
            text.get(from..from + len)
                .unwrap_or("")
                .to_ascii_lowercase()
        })
    };
    while let Some(lt) = text.get(at..).and_then(|rest| rest.find('<')) {
        let start = at + lt;
        let rest = text.get(start..).unwrap_or("");
        if rest.starts_with("<!--") {
            at = text
                .get(start + 4..)
                .and_then(|r| r.find("-->"))
                .map_or(text.len(), |end| start + 4 + end + 3);
            continue;
        }
        if rest.starts_with("</") {
            if let Some(name) = name_at(start + 2) {
                on(Tag::End {
                    name,
                    offset: start,
                });
            }
            at = start + 1;
            continue;
        }
        let Some(name) = name_at(start + 1) else {
            // A declaration, or a `<` in text.
            at = start + 1;
            continue;
        };
        let (attributes, end) = attributes(text, start + 1 + name.len());
        at = end;
        let raw = matches!(name.as_str(), "script" | "style" | "textarea" | "title");
        on(Tag::Start {
            name: name.clone(),
            offset: start,
            attributes,
            end,
        });
        if raw {
            // Raw text up to the matching end tag.
            let close = format!("</{name}");
            at = text
                .get(at..)
                .and_then(|r| r.to_ascii_lowercase().find(&close))
                .map_or(text.len(), |i| at + i);
        }
    }
}

/// The content of a file's one `<signal-panel>` element, as byte offsets:
/// after its start tag's `>`, and the `<` of its end tag, found as the
/// start tags are (outside comments, scripts and the other raw text), so a
/// `</signal-panel>` in a comment or a script is not its end. Else why the
/// file has no one panel element to edit (ADR 0026 §5).
pub fn panel_content(text: &str) -> Result<(usize, usize), String> {
    let mut starts = Vec::new();
    let mut ends = Vec::new();
    scan(text, |tag| match tag {
        Tag::Start {
            name, offset, end, ..
        } if name == PANEL_ELEMENT => starts.push((offset, end)),
        Tag::End { name, offset } if name == PANEL_ELEMENT => ends.push(offset),
        _ => {}
    });
    let line = |offset: usize| text.get(..offset).unwrap_or("").matches('\n').count() + 1;
    match starts.as_slice() {
        [] => Err(format!("the file has no <{PANEL_ELEMENT}> element")),
        [(start, content)] => ends
            .iter()
            .copied()
            .find(|end| end >= content)
            .map(|end| (*content, end))
            .ok_or_else(|| {
                format!(
                    "<{PANEL_ELEMENT}> (line {}) has no end tag outside comments and scripts",
                    line(*start)
                )
            }),
        many => Err(format!(
            "the file has {} <{PANEL_ELEMENT}> elements (lines {}); the editor edits a file with one",
            many.len(),
            many.iter()
                .map(|(offset, _)| line(*offset).to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// The attributes of a start tag from byte `at` (after its name), and the
/// offset after its `>`.
pub(super) fn attributes(text: &str, mut at: usize) -> (Vec<Attribute>, usize) {
    let bytes = text.as_bytes();
    let mut found: Vec<Attribute> = Vec::new();
    let skip_space = |mut at: usize| {
        while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        at
    };
    loop {
        at = skip_space(at);
        match bytes.get(at) {
            None => return (found, text.len()),
            Some(b'>') => return (found, at + 1),
            Some(b'/') => {
                at += 1;
                continue;
            }
            Some(_) => {}
        }
        let begin = at;
        while bytes
            .get(at)
            .is_some_and(|b| !b.is_ascii_whitespace() && !matches!(b, b'=' | b'>' | b'/'))
        {
            at += 1;
        }
        let name = text.get(begin..at).unwrap_or("").to_ascii_lowercase();
        let after = skip_space(at);
        let value = if bytes.get(after) == Some(&b'=') {
            let start = skip_space(after + 1);
            match bytes.get(start) {
                Some(&quote) if quote == b'"' || quote == b'\'' => {
                    let end = text
                        .get(start + 1..)
                        .and_then(|r| r.find(quote as char))
                        .map_or(text.len(), |i| start + 1 + i);
                    at = (end + 1).min(text.len());
                    Some((start + 1, end))
                }
                _ => {
                    let mut end = start;
                    while bytes
                        .get(end)
                        .is_some_and(|b| !b.is_ascii_whitespace() && *b != b'>')
                    {
                        end += 1;
                    }
                    at = end;
                    Some((start, end))
                }
            }
        } else {
            at = after.max(at);
            None
        };
        if at == begin {
            // Nothing consumed: a stray character.
            at += 1;
            continue;
        }
        if !name.is_empty() && !found.iter().any(|a| a.name == name) {
            let (value, offsets) = match value {
                Some((start, end)) => {
                    let (decoded, offsets) = decode(text.get(start..end).unwrap_or(""), start);
                    (Some((decoded, start)), offsets)
                }
                None => (None, Vec::new()),
            };
            found.push(Attribute {
                name,
                value,
                offsets,
            });
        }
    }
}

/// The numeric references HTML replaces (0x80 to 0x9F, read as
/// windows-1252), as the tokenizer's table.
const C1: [(u32, char); 27] = [
    (0x80, '\u{20ac}'),
    (0x82, '\u{201a}'),
    (0x83, '\u{192}'),
    (0x84, '\u{201e}'),
    (0x85, '\u{2026}'),
    (0x86, '\u{2020}'),
    (0x87, '\u{2021}'),
    (0x88, '\u{2c6}'),
    (0x89, '\u{2030}'),
    (0x8a, '\u{160}'),
    (0x8b, '\u{2039}'),
    (0x8c, '\u{152}'),
    (0x8e, '\u{17d}'),
    (0x91, '\u{2018}'),
    (0x92, '\u{2019}'),
    (0x93, '\u{201c}'),
    (0x94, '\u{201d}'),
    (0x95, '\u{2022}'),
    (0x96, '\u{2013}'),
    (0x97, '\u{2014}'),
    (0x98, '\u{2dc}'),
    (0x99, '\u{2122}'),
    (0x9a, '\u{161}'),
    (0x9b, '\u{203a}'),
    (0x9c, '\u{153}'),
    (0x9e, '\u{17e}'),
    (0x9f, '\u{178}'),
];

/// The longest name of the named-reference table that `rest` (the text
/// after an `&`) starts with, and its value.
fn named(rest: &str) -> Option<(&'static str, &'static str)> {
    let longest = rest
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b';')
        .count()
        .min(32);
    (1..=longest).rev().find_map(|len| {
        let prefix = rest.get(..len)?;
        ENTITIES
            .binary_search_by(|(name, _)| name.as_bytes().cmp(prefix.as_bytes()))
            .ok()
            .and_then(|i| ENTITIES.get(i).copied())
    })
}

/// `raw` (an attribute value at source offset `start`) with its character
/// references decoded as the HTML tokenizer decodes them in an attribute
/// value, and the source offset of each decoded byte. A named reference is
/// the longest name of the WHATWG table; one without `;` followed by `=` or
/// an ASCII letter or digit is left as written (the attribute-value rule).
pub(super) fn decode(raw: &str, start: usize) -> (String, Vec<usize>) {
    let mut decoded = String::with_capacity(raw.len());
    let mut offsets = Vec::with_capacity(raw.len());
    let mut push = |text: &str, at: usize, decoded: &mut String| {
        decoded.push_str(text);
        offsets.extend(std::iter::repeat_n(start + at, text.len()));
    };
    let mut i = 0;
    while let Some(c) = raw.get(i..).and_then(|r| r.chars().next()) {
        let rest = raw.get(i + 1..).unwrap_or("");
        let reference: Option<(String, usize)> = if c != '&' {
            None
        } else if let Some(number) = rest.strip_prefix('#') {
            let (hex, digits) = match number.strip_prefix(['x', 'X']) {
                Some(digits) => (true, digits),
                None => (false, number),
            };
            let len = digits
                .bytes()
                .take_while(|b| {
                    if hex {
                        b.is_ascii_hexdigit()
                    } else {
                        b.is_ascii_digit()
                    }
                })
                .count();
            (len > 0).then(|| {
                let text = digits.get(..len).unwrap_or("");
                // Too large for u32 is above 0x10FFFF too: U+FFFD.
                let code = u32::from_str_radix(text, if hex { 16 } else { 10 }).unwrap_or(0);
                let value = C1
                    .iter()
                    .find(|(c1, _)| *c1 == code)
                    .map(|(_, c)| *c)
                    .or_else(|| char::from_u32(code).filter(|&c| c != '\0'))
                    .unwrap_or('\u{fffd}');
                // `&`, `#`, the `x`, the digits and an optional `;`.
                let semicolon = digits.get(len..).is_some_and(|r| r.starts_with(';'));
                (
                    value.to_string(),
                    2 + usize::from(hex) + len + usize::from(semicolon),
                )
            })
        } else {
            named(rest).and_then(|(name, value)| {
                let next = rest.as_bytes().get(name.len());
                let kept = !name.ends_with(';')
                    && next.is_some_and(|b| *b == b'=' || b.is_ascii_alphanumeric());
                (!kept).then(|| (value.to_owned(), 1 + name.len()))
            })
        };
        match reference {
            Some((value, used)) => {
                push(&value, i, &mut decoded);
                i += used;
            }
            None => {
                let mut buffer = [0; 4];
                push(c.encode_utf8(&mut buffer), i, &mut decoded);
                i += c.len_utf8();
            }
        }
    }
    (decoded, offsets)
}
