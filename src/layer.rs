// SPDX-License-Identifier: GPL-2.0-only
//! PerlIO's `:encoding(UTF-8)` read layer, as PerlIO::encoding 0.31 and
//! Encode 3.24 run it.
//!
//! * A fill decodes at most 1024 raw bytes. A sequence cut off at the end of
//!   a fill is carried into the next fill only when the bytes present can
//!   still begin a well-formed character. Carried bytes count toward the
//!   next fill's 1024, so later fill boundaries shift.
//! * A fill takes only what the layer below holds, and that layer reads 8192
//!   bytes at a time, so a fill can come up short at each 8192-byte mark.
//! * Malformed bytes become `\xHH` text plus a warning. Bytes still carried
//!   at end of input are dropped without one.
//! * The warning names the statement Perl was running when the fill
//!   happened and, once the handle has returned a record, the handle and
//!   `$.`.
use crate::perl::{self, Reader, Source};
use std::borrow::Cow;
use std::io::Read;

/// Raw bytes per fill.
const FILL: usize = 1024;
/// The buffer size of the layer below.
const LOWER: usize = 8192;

/// Perl's UTF8SKIP: the length a lead byte announces.
fn skip(lead: u8) -> usize {
    match lead {
        0x00..=0xbf => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        0xf8..=0xfb => 5,
        0xfc..=0xfd => 6,
        0xfe => 7,
        0xff => 13,
    }
}

fn is_continuation(b: u8) -> bool {
    b & 0xc0 == 0x80
}

/// Whether a lead byte and the continuation bytes after it can still begin
/// a well-formed character (Unicode table 3-7).
fn valid_prefix(p: &[u8]) -> bool {
    let second = match p[0] {
        0xc2..=0xdf | 0xe1..=0xec | 0xee..=0xef | 0xf1..=0xf3 => 0x80..=0xbf,
        0xe0 => 0xa0..=0xbf,
        0xed => 0x80..=0x9f,
        0xf0 => 0x90..=0xbf,
        0xf4 => 0x80..=0x8f,
        _ => return false,
    };
    p.get(1).is_none_or(|b| second.contains(b))
}

/// Encode's strict UTF-8 rejects noncharacters.
fn is_nonchar(c: char) -> bool {
    let c = c as u32;
    (0xfdd0..=0xfdef).contains(&c) || c & 0xfffe == 0xfffe
}

/// The longest prefix of `bytes` that strict UTF-8 accepts.
fn valid_run(bytes: &[u8]) -> &str {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) => std::str::from_utf8(&bytes[..e.valid_up_to()]).unwrap_or_default(),
    };
    // A noncharacter needs a lead byte EF or F0 to F4.
    if !text
        .bytes()
        .any(|b| b == 0xef || (0xf0..=0xf4).contains(&b))
    {
        return text;
    }
    match text.char_indices().find(|&(_, c)| is_nonchar(c)) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

/// What the decoder does with the bytes at the start of `rest`, where
/// strict UTF-8 stopped.
enum Step {
    Malformed(usize),
    Carry,
}

fn step(rest: &[u8]) -> Step {
    let need = skip(rest[0]);
    let have = 1 + rest[1..]
        .iter()
        .take(need - 1)
        .take_while(|&&b| is_continuation(b))
        .count();
    if have < need && have == rest.len() && valid_prefix(rest) {
        Step::Carry
    } else {
        // Complete but invalid (overlong, surrogate, above U+10FFFF, Perl's
        // extended forms, a noncharacter), or cut short.
        Step::Malformed(have.min(need))
    }
}

/// The decoding state of one handle.
pub struct Decoder {
    reader: Reader,
    carry: Vec<u8>,
    /// Everything decoded so far.
    pub out: String,
}

impl Decoder {
    pub fn new(reader: Reader) -> Self {
        Decoder {
            reader,
            carry: Vec::new(),
            out: String::new(),
        }
    }

    /// Room for fresh bytes in the next fill.
    fn room(&self) -> usize {
        FILL - self.carry.len()
    }

    /// Where a warning from the current fill points; `prior` is the text
    /// decoded before it.
    fn location(&self, prior: usize) -> String {
        let r = &self.reader;
        let prior = &self.out[..prior];
        let lines = prior.bytes().filter(|&b| b == b'\n').count();
        match r.source {
            Source::Handle(handle) if lines > 0 => {
                let end = prior.rfind('\n').unwrap_or(0);
                let begin = prior[..end].rfind('\n').map_or(0, |i| i + 1);
                let line = (r.later_line)(&prior[begin..=end]);
                format!(
                    "{} line {line}, <{handle}> line {lines}.\n",
                    perl::program()
                )
            }
            Source::Command => perl::place(r.first_line),
            _ => format!("{} line {}.\n", perl::program(), r.first_line),
        }
    }

    /// Decode one fill: the carried bytes, then `fresh`.
    fn fill(&mut self, fresh: &[u8]) {
        let buf: Cow<[u8]> = if self.carry.is_empty() {
            Cow::Borrowed(fresh)
        } else {
            let mut joined = std::mem::take(&mut self.carry);
            joined.extend_from_slice(fresh);
            Cow::Owned(joined)
        };
        let prior = self.out.len();
        let mut location: Option<String> = None;
        let mut at = 0;
        while at < buf.len() {
            let run = valid_run(&buf[at..]);
            self.out.push_str(run);
            at += run.len();
            if at == buf.len() {
                break;
            }
            match step(&buf[at..]) {
                Step::Carry => {
                    self.carry = buf[at..].to_vec();
                    break;
                }
                Step::Malformed(len) => {
                    let token: String = buf[at..at + len]
                        .iter()
                        .map(|b| format!("\\x{b:02X}"))
                        .collect();
                    let place = location.get_or_insert_with(|| self.location(prior));
                    perl::warn(&format!(
                        "UTF-8 \"{token}\" does not map to Unicode at {place}"
                    ));
                    self.out.push_str(&token);
                    at += len;
                }
            }
        }
    }
}

/// Decode a whole input as a loop reading a file or pipe to its end does,
/// with every byte already available.
pub fn decode(bytes: &[u8], reader: Reader) -> String {
    let mut d = Decoder::new(reader);
    d.out.reserve(bytes.len());
    let mut pos = 0;
    while pos < bytes.len() {
        let lower_end = ((pos / LOWER + 1) * LOWER).min(bytes.len());
        let take = d.room().min(lower_end - pos);
        d.fill(&bytes[pos..pos + take]);
        pos += take;
    }
    d.out
}

/// `<STDIN>` one record at a time, for the interactive menu. The layer
/// below takes whatever one read(2) returns: a whole pipe buffer, or one
/// line from a terminal.
pub struct StdinLines {
    d: Decoder,
    lower: Vec<u8>,
    lower_at: usize,
    returned: usize,
    records: usize,
    eof: bool,
}

impl StdinLines {
    pub fn new(reader: Reader) -> Self {
        StdinLines {
            d: Decoder::new(reader),
            lower: Vec::new(),
            lower_at: 0,
            returned: 0,
            records: 0,
            eof: false,
        }
    }

    /// The next record with its newline, or `None` at end of input.
    pub fn read_line(&mut self) -> Option<String> {
        let line = self.next_record();
        if line.is_some() {
            self.records += 1;
        }
        if let Source::Handle(handle) = self.d.reader.source {
            perl::set_last_read(Some((handle, self.records)));
        }
        line
    }

    fn next_record(&mut self) -> Option<String> {
        loop {
            let pending = &self.d.out[self.returned..];
            if let Some(i) = pending.find('\n') {
                let line = pending[..=i].to_owned();
                self.returned += i + 1;
                return Some(line);
            }
            if self.eof {
                if pending.is_empty() {
                    return None;
                }
                let line = pending.to_owned();
                self.returned = self.d.out.len();
                return Some(line);
            }
            if self.lower_at == self.lower.len() {
                self.lower.resize(LOWER, 0);
                self.lower_at = 0;
                let n = std::io::stdin().lock().read(&mut self.lower).unwrap_or(0);
                self.lower.truncate(n);
                if n == 0 {
                    // Bytes still carried are dropped.
                    self.eof = true;
                    continue;
                }
            }
            let take = self.d.room().min(self.lower.len() - self.lower_at);
            let fresh = self.lower[self.lower_at..self.lower_at + take].to_vec();
            self.lower_at += take;
            self.d.fill(&fresh);
        }
    }
}

thread_local! {
    static STDIN: std::cell::RefCell<StdinLines> =
        std::cell::RefCell::new(StdinLines::new(Reader::handle(1961, |_| 1961, "STDIN")));
}

/// `my $input = <STDIN>;` (line 1961). One handle serves every menu,
/// including those of reruns.
pub fn stdin_line() -> Option<String> {
    STDIN.with_borrow_mut(StdinLines::read_line)
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Reader = Reader::handle(1, |_| 2, "$f");

    #[test]
    fn malformed_tokens() {
        assert_eq!(decode(b"a\xe9 b", R), "a\\xE9 b");
        assert_eq!(decode(b"\xc0\xaf", R), "\\xC0\\xAF");
        assert_eq!(decode(b"\xef\xbf\xbf", R), "\\xEF\\xBF\\xBF");
        assert_eq!(
            decode(b"\xf8\x88\x80\x80\x80Z", R),
            "\\xF8\\x88\\x80\\x80\\x80Z"
        );
        assert_eq!(decode(b"ok\xe2\x82", R), "ok");
        assert_eq!(decode(b"ok\xe9\n", R), "ok\\xE9\n");
        assert_eq!(decode(b"ok\xff", R), "ok\\xFF");
    }

    #[test]
    fn carries_only_valid_prefixes() {
        let mut d = vec![b'a'; 1023];
        d.extend_from_slice(b"\xc3\xa9!");
        assert_eq!(decode(&d, R).chars().filter(|&c| c == 'é').count(), 1);
        assert!(matches!(step(b"\xe0\xa0"), Step::Carry));
        assert!(matches!(step(b"\xe0\x80"), Step::Malformed(2)));
        assert!(matches!(step(b"\xf8\x88"), Step::Malformed(2)));
        assert!(matches!(step(b"\xc0"), Step::Malformed(1)));
        assert!(matches!(step(b"\xe9A"), Step::Malformed(1)));
    }
}
