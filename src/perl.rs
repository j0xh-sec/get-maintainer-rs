// SPDX-License-Identifier: GPL-2.0-only
//! Perl runtime behaviors that are observable in upstream's output and exit
//! status: errno and `$?` (which decide `die` exit codes), file tests, the
//! `:encoding(UTF-8)` input layer with its malformed-input warnings, and
//! string helpers with Perl semantics.
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
};

pub const ENOTTY: i32 = 25;
const EISDIR: i32 = 21;

thread_local! {
    static ERRNO: Cell<i32> = const { Cell::new(0) };
    static CHILD: Cell<i32> = const { Cell::new(0) };
    static PROGRAM: RefCell<String> = const { RefCell::new(String::new()) };
}

pub fn set_program(name: &str) {
    PROGRAM.with_borrow_mut(|p| *p = name.to_owned());
}

/// `$P`, the program name exactly as invoked.
pub fn program() -> String {
    PROGRAM.with_borrow(Clone::clone)
}

pub fn errno() -> i32 {
    ERRNO.get()
}

pub fn set_errno(value: i32) {
    ERRNO.set(value);
}

/// `$?` after a child process: the raw wait status.
pub fn set_child_status(status: i32) {
    CHILD.set(status);
}

pub fn child_status() -> i32 {
    CHILD.get()
}

/// `$!` in string context: the C library message, or "" when zero.
pub fn errno_text() -> String {
    match errno() {
        0 => String::new(),
        e => strerror(e),
    }
}

/// The C library text for an errno value, as Perl's `$!` prints it.
pub fn strerror(code: i32) -> String {
    let text = io::Error::from_raw_os_error(code).to_string();
    // std appends " (os error N)"; Perl prints the bare message.
    match text.rfind(" (os error ") {
        Some(at) => text[..at].to_owned(),
        None => text,
    }
}

fn os(path: &str) -> &Path {
    Path::new(OsStr::from_bytes(path.as_bytes()))
}

fn stat(path: &str) -> Option<fs::Metadata> {
    match fs::metadata(os(path)) {
        Ok(meta) => Some(meta),
        Err(e) => {
            set_errno(e.raw_os_error().unwrap_or(2));
            None
        }
    }
}

/// Perl's `-e`.
pub fn exists(path: &str) -> bool {
    stat(path).is_some()
}

/// Perl's `-f`.
pub fn is_file(path: &str) -> bool {
    stat(path).is_some_and(|m| m.is_file())
}

/// Perl's `-d`.
pub fn is_dir(path: &str) -> bool {
    stat(path).is_some_and(|m| m.is_dir())
}

/// Perl's `-t` on a file descriptor.
pub fn is_tty(fd: i32) -> bool {
    use std::io::IsTerminal;
    let tty = match fd {
        0 => io::stdin().is_terminal(),
        1 => io::stdout().is_terminal(),
        _ => io::stderr().is_terminal(),
    };
    if !tty {
        set_errno(ENOTTY);
    }
    tty
}

/// Write to stderr through the UTF-8 layer.
pub fn warn(message: &str) {
    let _ = io::stderr().lock().write_all(message.as_bytes());
}

/// Perl's `die`: the message, then exit with errno, else `$? >> 8`, else 255.
pub fn die(message: &str) -> ! {
    crate::flush_stdout();
    warn(message);
    let code = match (errno(), child_status() >> 8) {
        (e, _) if e != 0 => e & 0xff,
        (0, s) if s != 0 => s & 0xff,
        _ => 255,
    };
    std::process::exit(code);
}

/// What a decoding warning names besides the line.
#[derive(Clone, Copy)]
pub enum Source {
    /// A handle read record by record: `<$name> line $.` once `$.` > 0.
    Handle(&'static str),
    /// A whole-file read with `$/` undefined: `$.` stays 0 while it reads.
    Slurp,
    /// Backticks, which leave the last-read handle as it was.
    Command,
}

/// Where a reader's decoding warnings point. Perl reports the statement it
/// was running when the layer filled: the read itself for the first fill,
/// and for a `while (<$fh>)` loop the last statement the previous record
/// ran (`next` and leaving a block that declares a `my` variable both
/// restore the enclosing statement's line).
#[derive(Clone, Copy)]
pub struct Reader {
    pub first_line: u32,
    /// The line for a later fill, given the previous record.
    pub later_line: fn(&str) -> u32,
    pub source: Source,
}

impl Reader {
    pub const fn handle(first_line: u32, later_line: fn(&str) -> u32, name: &'static str) -> Self {
        Reader {
            first_line,
            later_line,
            source: Source::Handle(name),
        }
    }

    pub const fn slurp(line: u32) -> Self {
        Reader {
            first_line: line,
            later_line: |_| 0,
            source: Source::Slurp,
        }
    }

    pub const fn command(line: u32) -> Self {
        Reader {
            first_line: line,
            later_line: |_| 0,
            source: Source::Command,
        }
    }
}

pub use crate::layer::decode;

thread_local! {
    /// The handle Perl's warnings name (`PL_last_in_gv`) and its `$.`.
    static LAST_READ: Cell<Option<(&'static str, usize)>> = const { Cell::new(None) };
}

pub fn set_last_read(handle: Option<(&'static str, usize)>) {
    LAST_READ.set(handle);
}

/// `PROGRAM line N.` as a Perl-generated warning ends, with
/// `, <FH> line M` while the last-read handle has returned records.
pub fn place(line: u32) -> String {
    match LAST_READ.get() {
        Some((handle, n)) if n > 0 => format!("{} line {line}, <{handle}> line {n}.\n", program()),
        _ => format!("{} line {line}.\n", program()),
    }
}

/// How a file read ends, for errno purposes.
pub enum Opened {
    Text(String),
    Failed,
}

/// Open and read a whole file through the UTF-8 layer, as a Perl loop that
/// reads to end of file. Success leaves errno at 0 (EOF); failure leaves
/// the open error. A directory opens but reads nothing (EISDIR).
pub fn read_text(path: &str, reader: Reader) -> Opened {
    // The lexical handle becomes the last-read one, then is closed and freed.
    set_last_read(None);
    match fs::read(os(path)) {
        Ok(bytes) => {
            set_errno(0);
            Opened::Text(decode(&bytes, reader))
        }
        Err(e) if e.raw_os_error() == Some(EISDIR) => {
            set_errno(EISDIR);
            Opened::Text(String::new())
        }
        Err(e) => {
            set_errno(e.raw_os_error().unwrap_or(2));
            Opened::Failed
        }
    }
}

/// File::Spec::Unix::canonpath.
pub fn canonpath(path: &str) -> String {
    let mut p = path.to_owned();
    while p.contains("//") {
        p = p.replace("//", "/");
    }
    // xx/././xx -> xx/xx
    loop {
        let next = collapse_dot(&p);
        if next == p {
            break;
        }
        p = next;
    }
    if p != "./" {
        while let Some(rest) = p.strip_prefix("./") {
            p = rest.to_owned();
        }
    }
    if let Some(rest) = p.strip_prefix('/') {
        let mut rest = rest;
        while let Some(r) = rest.strip_prefix("../") {
            rest = r;
        }
        p = format!("/{rest}");
    }
    if p == "/.." {
        p = "/".into();
    }
    if p.len() > 1 && p.ends_with('/') {
        p.pop();
    }
    p
}

/// One pass of `s{(?:/\.)+(?:/|\z)}{/}g`.
fn collapse_dot(p: &str) -> String {
    let bytes = p.as_bytes();
    let mut out = String::with_capacity(p.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' {
            let mut j = i;
            let mut any = false;
            while j + 1 < bytes.len() && bytes[j] == b'/' && bytes[j + 1] == b'.' {
                let after = j + 2;
                if after == bytes.len() || bytes[after] == b'/' {
                    any = true;
                    j = after;
                } else {
                    break;
                }
            }
            if any {
                out.push('/');
                i = if j < bytes.len() && bytes[j] == b'/' {
                    j + 1
                } else {
                    j
                };
                continue;
            }
        }
        let c = p[i..].chars().next().unwrap_or('\0');
        out.push(c);
        i += c.len_utf8().max(1);
    }
    out
}

/// Perl's `split(/:/, s)` and similar single-separator splits: leading and
/// inner empty fields are kept, trailing empty fields are dropped.
pub fn split_keep(s: &str, sep: char) -> Vec<String> {
    let mut parts: Vec<String> = s.split(sep).map(str::to_owned).collect();
    while parts.last().is_some_and(String::is_empty) {
        parts.pop();
    }
    parts
}

/// Upstream's `which(bin)` over `$ENV{PATH}`.
pub fn which(bin: &str) -> String {
    let Some(path) = std::env::var_os("PATH") else {
        warn(&format!(
            "Use of uninitialized value $ENV{{\"PATH\"}} in split at {}",
            place(1562)
        ));
        return String::new();
    };
    let path = String::from_utf8_lossy(path.as_bytes()).into_owned();
    for dir in split_keep(&path, ':') {
        let candidate = format!("{dir}/{bin}");
        if exists(&candidate) {
            return candidate;
        }
    }
    String::new()
}

/// Keep the first occurrence of each element.
pub fn uniq(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter(|s| seen.insert(s.clone()))
        .collect()
}

/// `sort`, then `uniq`.
pub fn sort_and_uniq(mut items: Vec<String>) -> Vec<String> {
    items.sort();
    items.dedup();
    items
}

/// `sprintf("%.0f", x)`: round half to even on exact binary halves.
pub fn round0(x: f64) -> String {
    format!("{x:.0}")
}

/// Perl truthiness of a string value.
pub fn truthy(s: &str) -> bool {
    !(s.is_empty() || s == "0")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonpath_rules() {
        assert_eq!(canonpath("./a//b/./c/"), "a/b/c");
        assert_eq!(
            canonpath("./drivers/demo/../demo/core.c"),
            "drivers/demo/../demo/core.c"
        );
        assert_eq!(canonpath("/../x"), "/x");
        assert_eq!(canonpath("a/."), "a");
    }

    #[test]
    fn rounding_and_split() {
        assert_eq!(
            (round0(0.5), round0(1.5), round0(2.5), round0(33.333)),
            ("0".into(), "2".into(), "2".into(), "33".into())
        );
        assert_eq!(split_keep(".::x:", ':'), [".", "", "x"]);
    }
}
