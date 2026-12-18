// SPDX-License-Identifier: GPL-2.0-only
//! Regular expressions built from data (MAINTAINERS entries, roles, file
//! names) that Perl compiles at run time. When one does not compile,
//! upstream dies with Perl's diagnostic.
//!
//! The messages are Perl 5.44's for the error kinds below. PCRE2 reports
//! an error code and offset; Perl's `<-- HERE` mark is placed where Perl
//! places it, which a short scan of the pattern finds where the two differ.
use crate::perl;
use crate::regex::{self, EXTENDED, Regex};
use std::rc::Rc;

// PCRE2 compile error codes (pcre2.h).
const END_BACKSLASH: i32 = 101;
const CLASS_RANGE_ORDER: i32 = 108;
const MISSING_SQUARE_BRACKET: i32 = 106;
const QUANTIFIER_INVALID: i32 = 109;
const INVALID_AFTER_PARENS_QUERY: i32 = 111;
const MISSING_CLOSING_PARENTHESIS: i32 = 114;
const BAD_SUBPATTERN_REFERENCE: i32 = 115;
const UNMATCHED_CLOSING_PARENTHESIS: i32 = 122;
const LOOKBEHIND_NOT_FIXED_LENGTH: i32 = 125;
const UNKNOWN_POSIX_CLASS: i32 = 130;
const MISSING_NAME_TERMINATOR: i32 = 142;
const UNKNOWN_UNICODE_PROPERTY: i32 = 147;
const VERB_UNKNOWN: i32 = 160;

/// Compile a pattern at upstream line `line`, or die as Perl does.
pub fn compile(pattern: &str, flags: u32, line: u32) -> Rc<Regex> {
    if let Some(compiled) = regex::re(pattern, flags) {
        return compiled;
    }
    let (code, offset) = regex::compile_error(pattern, flags).unwrap_or((0, pattern.len()));
    let message = diagnostic(pattern, flags, code, offset.min(pattern.len()));
    perl::die(&format!("{message} at {}", perl::place(line)))
}

/// Whether a pattern compiles. Used to keep shortcuts from skipping a
/// pattern that upstream would die on.
pub fn compiles(pattern: &str, flags: u32) -> bool {
    regex::re(pattern, flags).is_some()
}

fn marked(description: &str, pattern: &str, here: usize) -> String {
    let here = floor_boundary(pattern, here);
    format!(
        "{description} in regex; marked by <-- HERE in m/{} <-- HERE {}/",
        &pattern[..here],
        &pattern[here..]
    )
}

fn floor_boundary(s: &str, mut at: usize) -> usize {
    at = at.min(s.len());
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn diagnostic(pattern: &str, flags: u32, code: i32, offset: usize) -> String {
    // PCRE2's offsets differ between releases (10.42, 10.46 and 10.50 do
    // not agree), so every mark comes from a scan of the pattern, and the
    // offset only picks the construct it refers to.
    let scan = Scan::of(pattern, flags & EXTENDED != 0);
    let after = |c: Option<usize>| c.map_or(offset, |i| i + 1);
    let before = |needle: &str| last_at_or_before(pattern, needle, offset);
    match code {
        END_BACKSLASH => format!("Trailing \\ in regex m/{pattern}/"),
        MISSING_CLOSING_PARENTHESIS => match scan.open_group {
            Some(i) if pattern[i + 1..] == *"?" => marked("Sequence (? incomplete", pattern, i + 2),
            open => marked("Unmatched (", pattern, after(open)),
        },
        UNMATCHED_CLOSING_PARENTHESIS => marked("Unmatched )", pattern, after(scan.stray_close)),
        MISSING_SQUARE_BRACKET => marked("Unmatched [", pattern, after(scan.open_class)),
        QUANTIFIER_INVALID => match scan.bad_quantifier {
            Some((at, nested)) => {
                let what = if nested {
                    "Nested quantifiers"
                } else {
                    "Quantifier follows nothing"
                };
                marked(what, pattern, at + 1)
            }
            None => marked("Quantifier follows nothing", pattern, offset),
        },
        BAD_SUBPATTERN_REFERENCE => {
            let token = scan
                .references
                .iter()
                .find(|r| r.start <= offset && offset <= r.end);
            match token {
                Some(r) if r.named => {
                    marked("Reference to nonexistent named group", pattern, r.end - 1)
                }
                Some(r) => marked("Reference to nonexistent group", pattern, r.end),
                None => marked("Reference to nonexistent group", pattern, offset),
            }
        }
        INVALID_AFTER_PARENS_QUERY => match before("(?") {
            Some(i) => {
                let c = pattern[i + 2..].chars().next().unwrap_or('?');
                marked(
                    &format!("Sequence (?{c}...) not recognized"),
                    pattern,
                    i + 2 + c.len_utf8(),
                )
            }
            None => marked("Sequence (?...) not recognized", pattern, offset),
        },
        MISSING_NAME_TERMINATOR => {
            let here = before("(?").map_or(offset, |i| {
                let name = i + pattern[i..].find(['<', '\'']).map_or(2, |d| d + 1);
                name + pattern[name..]
                    .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(pattern.len() - name)
            });
            marked("Sequence (?<... not terminated", pattern, here)
        }
        CLASS_RANGE_ORDER => match last_at_or_before(pattern, "-", offset.saturating_sub(1)) {
            Some(dash) => {
                let start = pattern[..dash]
                    .char_indices()
                    .next_back()
                    .map_or(0, |(i, _)| i);
                let end = dash + 1 + pattern[dash + 1..].chars().next().map_or(0, char::len_utf8);
                marked(
                    &format!("Invalid [] range \"{}\"", &pattern[start..end]),
                    pattern,
                    end,
                )
            }
            None => marked("Invalid [] range", pattern, offset),
        },
        UNKNOWN_POSIX_CLASS => match before("[:") {
            Some(i) => {
                let end = pattern[i + 2..]
                    .find(":]")
                    .map_or(pattern.len(), |e| i + 2 + e + 2);
                marked(
                    &format!("POSIX class {} unknown", &pattern[i..end]),
                    pattern,
                    end,
                )
            }
            None => marked("POSIX class unknown", pattern, offset),
        },
        UNKNOWN_UNICODE_PROPERTY => {
            let start = before("\\p").max(before("\\P"));
            let (name, end) = match start {
                Some(i) if pattern[i + 2..].starts_with('{') => {
                    let close = pattern[i + 3..]
                        .find('}')
                        .map_or(pattern.len(), |e| i + 3 + e);
                    (&pattern[i + 3..close], (close + 1).min(pattern.len()))
                }
                Some(i) => {
                    let len = pattern[i + 2..].chars().next().map_or(0, char::len_utf8);
                    (&pattern[i + 2..i + 2 + len], i + 2 + len)
                }
                None => ("", offset),
            };
            marked(
                &format!("Can't find Unicode property definition \"{name}\""),
                pattern,
                end,
            )
        }
        VERB_UNKNOWN => {
            let start = before("(*").map_or(offset, |i| i + 2);
            let end = pattern[start..]
                .find(')')
                .map_or(pattern.len(), |i| start + i + 1);
            let verb = pattern[start..end].trim_end_matches(')');
            marked(&format!("Unknown verb pattern '{verb}'"), pattern, end)
        }
        LOOKBEHIND_NOT_FIXED_LENGTH => {
            format!("Lookbehind longer than 255 not implemented in regex m/{pattern}/")
        }
        // Not calibrated against Perl: PCRE2's description, in Perl's form.
        _ => marked(&regex::error_text(code), pattern, offset),
    }
}

/// The last occurrence of `needle` that starts at or before `offset`.
fn last_at_or_before(pattern: &str, needle: &str, offset: usize) -> Option<usize> {
    let limit = floor_boundary(pattern, offset.saturating_add(needle.len()));
    pattern[..limit].rfind(needle)
}

/// A backreference: `\N`, `\gN`, `\g{N}`, or a named `\k<name>`,
/// `\k'name'`, `\k{name}`, `\g{name}`.
struct Reference {
    start: usize,
    end: usize,
    named: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Previous {
    Nothing,
    Atom,
    Quantifier,
    Modified,
}

/// What a left-to-right reading of the pattern finds: the innermost
/// unclosed `(`, an unterminated `[`, the first stray `)`, the first
/// misplaced quantifier (and whether it follows another), and the
/// backreferences.
struct Scan {
    open_group: Option<usize>,
    open_class: Option<usize>,
    stray_close: Option<usize>,
    bad_quantifier: Option<(usize, bool)>,
    references: Vec<Reference>,
}

impl Scan {
    fn of(pattern: &str, extended: bool) -> Self {
        let bytes = pattern.as_bytes();
        let mut scan = Scan {
            open_group: None,
            open_class: None,
            stray_close: None,
            bad_quantifier: None,
            references: Vec::new(),
        };
        let mut groups: Vec<usize> = Vec::new();
        let mut previous = Previous::Nothing;
        let mut i = 0;
        while i < bytes.len() {
            let c = bytes[i];
            match c {
                b'\\' => {
                    let (end, reference) = escape(pattern, i);
                    if let Some(named) = reference {
                        scan.references.push(Reference {
                            start: i,
                            end,
                            named,
                        });
                    }
                    previous = Previous::Atom;
                    i = end;
                }
                b'#' if extended => {
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                }
                c if extended && c.is_ascii_whitespace() => i += 1,
                b'(' => {
                    groups.push(i);
                    i = group_body(bytes, i);
                    previous = Previous::Nothing;
                }
                b')' => {
                    if groups.pop().is_none() && scan.stray_close.is_none() {
                        scan.stray_close = Some(i);
                    }
                    previous = Previous::Atom;
                    i += 1;
                }
                b'|' => {
                    previous = Previous::Nothing;
                    i += 1;
                }
                b'[' => match class_end(bytes, i) {
                    Some(end) => {
                        previous = Previous::Atom;
                        i = end + 1;
                    }
                    None => {
                        scan.open_class = Some(i);
                        break;
                    }
                },
                b'*' | b'+' | b'?' | b'{' => {
                    let counted = if c == b'{' {
                        counted_quantifier(bytes, i)
                    } else {
                        Some(i + 1)
                    };
                    let Some(end) = counted.filter(|_| c != b'{' || previous != Previous::Nothing)
                    else {
                        // A `{` that is not a quantifier is a literal.
                        previous = Previous::Atom;
                        i += 1;
                        continue;
                    };
                    previous = match previous {
                        Previous::Nothing => {
                            scan.bad_quantifier.get_or_insert((i, false));
                            Previous::Quantifier
                        }
                        Previous::Atom => Previous::Quantifier,
                        Previous::Quantifier if c == b'?' || c == b'+' => Previous::Modified,
                        Previous::Quantifier | Previous::Modified => {
                            scan.bad_quantifier.get_or_insert((i, true));
                            Previous::Quantifier
                        }
                    };
                    i = end;
                }
                _ => {
                    previous = Previous::Atom;
                    i += 1;
                }
            }
        }
        scan.open_group = groups.last().copied();
        scan
    }
}

/// The end of the escape at `start`, and for a backreference whether it is
/// named.
fn escape(pattern: &str, start: usize) -> (usize, Option<bool>) {
    let bytes = pattern.as_bytes();
    let next = start + 1;
    let Some(&c) = bytes.get(next) else {
        return (bytes.len(), None);
    };
    let braced_end = |from: usize| {
        if bytes.get(from) == Some(&b'{') {
            pattern[from..].find('}').map(|e| from + e + 1)
        } else {
            None
        }
    };
    match c {
        b'1'..=b'9' => {
            let digits = bytes[next..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
            (next + digits, Some(false))
        }
        b'g' => match braced_end(next + 1) {
            Some(end) => {
                let inner = &pattern[next + 2..end - 1];
                let named = !inner
                    .trim_start_matches('-')
                    .bytes()
                    .all(|b| b.is_ascii_digit());
                (end, Some(named))
            }
            None => {
                let sign = usize::from(bytes.get(next + 1) == Some(&b'-'));
                let digits = bytes[next + 1 + sign..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                (next + 1 + sign + digits, Some(false))
            }
        },
        b'k' => {
            let close = match bytes.get(next + 1) {
                Some(b'<') => b'>',
                Some(b'\'') => b'\'',
                Some(b'{') => b'}',
                _ => return (next + 1, None),
            };
            let end = bytes[next + 2..]
                .iter()
                .position(|&b| b == close)
                .map_or(bytes.len(), |p| next + 2 + p + 1);
            (end, Some(true))
        }
        b'x' | b'p' | b'P' | b'N' | b'o' => (braced_end(next + 1).unwrap_or(next + 2), None),
        _ => {
            let len = pattern[next..].chars().next().map_or(1, char::len_utf8);
            (next + len, None)
        }
    }
}

/// The index just after the opening of the group at `start`: past `(` and
/// any `?…` header such as `?:`, `?<=`, `?<name>` or `?P<name>`.
fn group_body(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    if bytes.get(i) != Some(&b'?') {
        return i;
    }
    i += 1;
    match bytes.get(i) {
        Some(b':' | b'=' | b'!' | b'>' | b'|') => i + 1,
        Some(b'<') if matches!(bytes.get(i + 1), Some(b'=' | b'!')) => i + 2,
        Some(b'<' | b'\'') => {
            let close = if bytes[i] == b'<' { b'>' } else { b'\'' };
            bytes[i + 1..]
                .iter()
                .position(|&b| b == close)
                .map_or(bytes.len(), |p| i + 1 + p + 1)
        }
        Some(b'P') if bytes.get(i + 1) == Some(&b'<') => bytes[i + 2..]
            .iter()
            .position(|&b| b == b'>')
            .map_or(bytes.len(), |p| i + 2 + p + 1),
        _ => i,
    }
}

/// The end of a counted quantifier `{n}`, `{n,}`, `{n,m}` or `{,m}` at
/// `start`, or `None` if the `{` is literal.
fn counted_quantifier(bytes: &[u8], start: usize) -> Option<usize> {
    let close = start + 1 + bytes[start + 1..].iter().position(|&b| b == b'}')?;
    let inner = &bytes[start + 1..close];
    let (low, high) = match inner.iter().position(|&b| b == b',') {
        Some(comma) => (&inner[..comma], Some(&inner[comma + 1..])),
        None => (inner, None),
    };
    let digits = |s: &[u8]| s.iter().all(u8::is_ascii_digit);
    let ok = match high {
        None => !low.is_empty() && digits(low),
        Some(high) => digits(low) && digits(high) && !(low.is_empty() && high.is_empty()),
    };
    ok.then_some(close + 1)
}

/// The index of the `]` closing the class that opens at `start`. A `]`
/// first in the class (after an optional `^`) is literal, and POSIX
/// `[:name:]` items nest.
fn class_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    if bytes.get(i) == Some(&b'^') {
        i += 1;
    }
    if bytes.get(i) == Some(&b']') {
        i += 1;
    }
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'[' if bytes.get(i + 1) == Some(&b':') => {
                let rest = &bytes[i + 2..];
                i = match rest.windows(2).position(|w| w == b":]") {
                    Some(p) => i + 2 + p + 2,
                    None => i + 1,
                };
            }
            b']' => return Some(i),
            _ => i += 1,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(pattern: &str, flags: u32) -> String {
        let (code, offset) = regex::compile_error(pattern, flags).expect("an invalid pattern");
        diagnostic(pattern, flags, code, offset)
    }

    /// Perl 5.44's messages for these patterns (`perl -e '"x" =~ m/$p/x'`).
    #[test]
    fn matches_perl_diagnostics() {
        let cases = [
            (
                "a(b",
                "Unmatched ( in regex; marked by <-- HERE in m/a( <-- HERE b/",
            ),
            (
                "((a",
                "Unmatched ( in regex; marked by <-- HERE in m/(( <-- HERE a/",
            ),
            (
                "a(b(c)",
                "Unmatched ( in regex; marked by <-- HERE in m/a( <-- HERE b(c)/",
            ),
            (
                "(a))",
                "Unmatched ) in regex; marked by <-- HERE in m/(a)) <-- HERE /",
            ),
            (
                "x[]a",
                "Unmatched [ in regex; marked by <-- HERE in m/x[ <-- HERE ]a/",
            ),
            (
                "x[^]",
                "Unmatched [ in regex; marked by <-- HERE in m/x[ <-- HERE ^]/",
            ),
            (
                "*a",
                "Quantifier follows nothing in regex; marked by <-- HERE in m/* <-- HERE a/",
            ),
            (
                "a|*",
                "Quantifier follows nothing in regex; marked by <-- HERE in m/a|* <-- HERE /",
            ),
            (
                "a**",
                "Nested quantifiers in regex; marked by <-- HERE in m/a** <-- HERE /",
            ),
            (
                "a{2}{3}",
                "Nested quantifiers in regex; marked by <-- HERE in m/a{2}{ <-- HERE 3}/",
            ),
            (
                "(a)\\2",
                "Reference to nonexistent group in regex; marked by <-- HERE in m/(a)\\2 <-- HERE /",
            ),
            (
                "\\k<nope>",
                "Reference to nonexistent named group in regex; marked by <-- HERE in m/\\k<nope <-- HERE >/",
            ),
            ("a\\", "Trailing \\ in regex m/a\\/"),
            (
                "(?z)",
                "Sequence (?z...) not recognized in regex; marked by <-- HERE in m/(?z <-- HERE )/",
            ),
            (
                "(?",
                "Sequence (? incomplete in regex; marked by <-- HERE in m/(? <-- HERE /",
            ),
            (
                "(?<x",
                "Sequence (?<... not terminated in regex; marked by <-- HERE in m/(?<x <-- HERE /",
            ),
            (
                "[z-a]",
                "Invalid [] range \"z-a\" in regex; marked by <-- HERE in m/[z-a <-- HERE ]/",
            ),
            (
                "[[:foo:]]",
                "POSIX class [:foo:] unknown in regex; marked by <-- HERE in m/[[:foo:] <-- HERE ]/",
            ),
            (
                "\\p{Foo}",
                "Can't find Unicode property definition \"Foo\" in regex; marked by <-- HERE in m/\\p{Foo} <-- HERE /",
            ),
            (
                "(*FOO)",
                "Unknown verb pattern 'FOO' in regex; marked by <-- HERE in m/(*FOO) <-- HERE /",
            ),
            (
                "(?<=a+)b",
                "Lookbehind longer than 255 not implemented in regex m/(?<=a+)b/",
            ),
        ];
        let wrong: Vec<String> = cases
            .iter()
            .filter(|(pattern, want)| message(pattern, EXTENDED) != *want)
            .map(|(pattern, want)| {
                format!(
                    "{pattern:?}\n  got:  {}\n  want: {want}",
                    message(pattern, EXTENDED)
                )
            })
            .collect();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
