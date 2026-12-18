// SPDX-License-Identifier: GPL-2.0-only
//! Perl-compatible regular expressions on PCRE2 in Unicode mode. Upstream
//! decodes all text as UTF-8, so its regexes use Unicode rules; patterns
//! here run with `PCRE2_UTF | PCRE2_UCP` and the Perl modifiers each call
//! site uses. Compiled patterns are cached per thread by source and flags,
//! because most patterns come from MAINTAINERS at run time.
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::c_void,
    ptr::{self, NonNull},
    rc::Rc,
};

type Handle = *mut c_void;

pub const CASELESS: u32 = 0x0000_0008;
pub const DOTALL: u32 = 0x0000_0020;
pub const EXTENDED: u32 = 0x0000_0080;
pub const MULTILINE: u32 = 0x0000_0400;
const UCP: u32 = 0x0002_0000;
const UTF: u32 = 0x0008_0000;
const NO_UTF_CHECK: u32 = 0x4000_0000;
const NO_JIT: u32 = 0x0000_2000;
const ERROR_NOMATCH: i32 = -1;
const ERROR_JIT_STACKLIMIT: i32 = -46;
const ERROR_MATCHLIMIT: i32 = -47;
const ERROR_DEPTHLIMIT: i32 = -53;
const ERROR_HEAPLIMIT: i32 = -63;
/// Backtracking budget for a retry after PCRE2's default limit. Perl has no
/// such limit, so a limit error must not silently read as "no match".
const RETRY_LIMIT: u32 = 1_000_000_000;

#[link(name = "pcre2-8")]
unsafe extern "C" {
    fn pcre2_compile_8(
        pattern: *const u8,
        length: usize,
        options: u32,
        error: *mut i32,
        offset: *mut usize,
        ctx: Handle,
    ) -> Handle;
    fn pcre2_code_free_8(code: Handle);
    fn pcre2_get_error_message_8(code: i32, buffer: *mut u8, length: usize) -> i32;
    fn pcre2_match_data_create_from_pattern_8(code: Handle, ctx: Handle) -> Handle;
    fn pcre2_match_data_free_8(data: Handle);
    fn pcre2_match_8(
        code: Handle,
        s: *const u8,
        n: usize,
        start: usize,
        flags: u32,
        data: Handle,
        ctx: Handle,
    ) -> i32;
    fn pcre2_get_ovector_pointer_8(data: Handle) -> *const usize;
    fn pcre2_match_context_create_8(general: Handle) -> Handle;
    fn pcre2_match_context_free_8(context: Handle);
    fn pcre2_set_match_limit_8(context: Handle, limit: u32) -> i32;
    fn pcre2_set_depth_limit_8(context: Handle, limit: u32) -> i32;
    fn pcre2_jit_compile_8(code: Handle, options: u32) -> i32;
}

struct RetryContext(Handle);

impl RetryContext {
    fn new() -> Self {
        // SAFETY: A null general context selects PCRE2's default allocator.
        let context = unsafe { pcre2_match_context_create_8(ptr::null_mut()) };
        if !context.is_null() {
            // SAFETY: context is a live match context owned by this value.
            unsafe {
                pcre2_set_match_limit_8(context, RETRY_LIMIT);
                pcre2_set_depth_limit_8(context, RETRY_LIMIT);
            }
        }
        Self(context)
    }
}

impl Drop for RetryContext {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: The context is exclusively owned and freed only here.
            unsafe { pcre2_match_context_free_8(self.0) };
        }
    }
}

/// Compiled patterns by source and flags; `None` caches a compile failure.
/// Compiled patterns by flags, then source; `None` caches a compile
/// failure. Keyed by flags first so a hit needs no allocation.
type Cache = HashMap<u32, HashMap<String, Option<Rc<Regex>>>>;

thread_local! {
    static RETRY: RetryContext = RetryContext::new();
    static CACHE: RefCell<Cache> = RefCell::new(HashMap::new());
}

pub struct Regex {
    code: NonNull<c_void>,
    data: NonNull<c_void>,
    calls: Cell<u16>,
}

impl Drop for Regex {
    fn drop(&mut self) {
        // SAFETY: These allocations are exclusively owned by this instance.
        unsafe {
            pcre2_match_data_free_8(self.data.as_ptr());
            pcre2_code_free_8(self.code.as_ptr());
        }
    }
}

/// Offsets of one match. Unset groups are `None`.
#[derive(Debug, Clone)]
pub struct Caps<'s> {
    text: &'s str,
    ranges: Vec<Option<(usize, usize)>>,
}

impl<'s> Caps<'s> {
    pub fn get(&self, n: usize) -> Option<&'s str> {
        self.ranges
            .get(n)
            .copied()
            .flatten()
            .map(|(s, e)| &self.text[s..e])
    }
    /// The group text, or "" when unset, as Perl's `$n` in string context.
    pub fn str(&self, n: usize) -> &'s str {
        self.get(n).unwrap_or("")
    }
    pub fn start(&self) -> usize {
        self.ranges[0].map_or(0, |r| r.0)
    }
    pub fn end(&self) -> usize {
        self.ranges[0].map_or(0, |r| r.1)
    }
}

impl Regex {
    fn compile(pattern: &str, flags: u32) -> Option<Self> {
        Self::compile_detailed(pattern, flags).ok()
    }

    /// Compile, or return PCRE2's error code and byte offset.
    fn compile_detailed(pattern: &str, flags: u32) -> Result<Self, (i32, usize)> {
        let (mut err, mut offset) = (0, 0);
        // SAFETY: The pattern slice has the supplied length and outlives the
        // call. PCRE2 copies what it needs. The out parameters are live.
        let code = unsafe {
            pcre2_compile_8(
                pattern.as_ptr(),
                pattern.len(),
                flags | UTF | UCP,
                &mut err,
                &mut offset,
                ptr::null_mut(),
            )
        };
        let code = NonNull::new(code).ok_or((err, offset))?;
        // SAFETY: code is a live compiled pattern; default allocator.
        let data =
            unsafe { pcre2_match_data_create_from_pattern_8(code.as_ptr(), ptr::null_mut()) };
        let Some(data) = NonNull::new(data) else {
            // SAFETY: Ownership of code has not been transferred yet.
            unsafe { pcre2_code_free_8(code.as_ptr()) };
            return Err((0, 0));
        };
        Ok(Self {
            code,
            data,
            calls: Cell::new(0),
        })
    }

    fn execute(&self, text: &str, start: usize) -> i32 {
        if start > text.len() {
            return ERROR_NOMATCH;
        }
        let calls = self.calls.get();
        if calls <= 32 {
            self.calls.set(calls + 1);
            if calls == 32 {
                // SAFETY: code is live and owned by this thread. A JIT
                // failure leaves the interpreter in use.
                unsafe { pcre2_jit_compile_8(self.code.as_ptr(), 1) };
            }
        }
        // SAFETY: The subject is a valid UTF-8 slice with its exact length,
        // the match data belongs to this pattern, and the context is null or
        // the live thread-local one. No callbacks are installed.
        let run = |options: u32, context: Handle| unsafe {
            pcre2_match_8(
                self.code.as_ptr(),
                text.as_ptr(),
                text.len(),
                start,
                options | NO_UTF_CHECK,
                self.data.as_ptr(),
                context,
            )
        };
        let attempt = |context: Handle| match run(0, context) {
            ERROR_JIT_STACKLIMIT => run(NO_JIT, context),
            result => result,
        };
        match attempt(ptr::null_mut()) {
            ERROR_MATCHLIMIT | ERROR_DEPTHLIMIT | ERROR_HEAPLIMIT => {
                RETRY.with(|retry| attempt(retry.0))
            }
            result => result,
        }
    }

    pub fn find_at<'s>(&self, text: &'s str, start: usize) -> Option<Caps<'s>> {
        let count = self.execute(text, start);
        if count <= 0 {
            return None;
        }
        // SAFETY: PCRE2 reports `count` populated pairs in the ovector of
        // this pattern's match data; they are copied before any other call.
        let raw = unsafe {
            std::slice::from_raw_parts(
                pcre2_get_ovector_pointer_8(self.data.as_ptr()),
                2 * count as usize,
            )
        };
        let ranges = raw
            .chunks(2)
            .map(|p| (p[0] != usize::MAX).then_some((p[0], p[1])))
            .collect();
        Some(Caps { text, ranges })
    }

    pub fn find<'s>(&self, text: &'s str) -> Option<Caps<'s>> {
        self.find_at(text, 0)
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.execute(text, 0) >= 0
    }

    /// All matches, as Perl's `m//g` in list context. An empty match
    /// advances by one character.
    pub fn all<'s>(&self, text: &'s str) -> Vec<Caps<'s>> {
        let mut out = Vec::new();
        let mut at = 0;
        while let Some(m) = self.find_at(text, at) {
            at = if m.end() == m.start() {
                next_char(text, m.end())
            } else {
                m.end()
            };
            out.push(m);
            if at > text.len() {
                break;
            }
        }
        out
    }

    /// Perl's `s///` (global or first), with the replacement computed from
    /// the captures. Returns the new text and the number of substitutions.
    pub fn replace(
        &self,
        text: &str,
        global: bool,
        mut with: impl FnMut(&Caps<'_>) -> String,
    ) -> (String, usize) {
        let mut out = String::with_capacity(text.len());
        let mut copied = 0;
        let mut at = 0;
        let mut count = 0;
        while let Some(m) = self.find_at(text, at) {
            out.push_str(&text[copied..m.start()]);
            out.push_str(&with(&m));
            copied = m.end();
            count += 1;
            if !global {
                break;
            }
            if m.end() == m.start() {
                if m.end() >= text.len() {
                    break;
                }
                let next = next_char(text, m.end());
                out.push_str(&text[m.end()..next]);
                copied = next;
                at = next;
            } else {
                at = m.end();
            }
        }
        out.push_str(&text[copied..]);
        (out, count)
    }
}

impl Regex {
    /// Perl's `split(/pattern/, text)`: no leading field from an empty match
    /// at position 0, and trailing empty fields removed.
    pub fn split(&self, text: &str) -> Vec<String> {
        let mut fields = Vec::new();
        let mut from = 0;
        for m in self.all(text) {
            if m.end() == 0 {
                continue;
            }
            if m.start() == m.end() && m.start() >= text.len() {
                break;
            }
            fields.push(text[from..m.start()].to_owned());
            from = m.end();
        }
        fields.push(text[from..].to_owned());
        while fields.last().is_some_and(String::is_empty) {
            fields.pop();
        }
        fields
    }
}

fn next_char(text: &str, at: usize) -> usize {
    text[at..]
        .chars()
        .next()
        .map_or(at + 1, |c| at + c.len_utf8())
}

/// The compiled pattern for `pattern` and `flags`, or `None` if PCRE2
/// rejects it. Compilation happens once per thread.
pub fn re(pattern: &str, flags: u32) -> Option<Rc<Regex>> {
    if let Some(hit) = CACHE.with_borrow(|c| c.get(&flags).and_then(|m| m.get(pattern)).cloned()) {
        return hit;
    }
    let compiled = Regex::compile(pattern, flags).map(Rc::new);
    CACHE.with_borrow_mut(|c| {
        c.entry(flags)
            .or_default()
            .insert(pattern.to_owned(), compiled.clone())
    });
    compiled
}

/// Why `pattern` does not compile: PCRE2's error code and byte offset.
pub fn compile_error(pattern: &str, flags: u32) -> Option<(i32, usize)> {
    Regex::compile_detailed(pattern, flags).err()
}

/// PCRE2's text for an error code.
pub fn error_text(code: i32) -> String {
    let mut buffer = [0u8; 256];
    // SAFETY: The buffer is writable for its full length, and PCRE2 writes
    // a NUL-terminated message of at most that length.
    let n = unsafe { pcre2_get_error_message_8(code, buffer.as_mut_ptr(), buffer.len()) };
    let n = usize::try_from(n).unwrap_or(0).min(buffer.len());
    String::from_utf8_lossy(&buffer[..n]).into_owned()
}

/// Match helpers for fixed, known-good patterns in this program.
pub trait Match {
    fn has(&self, pattern: &str) -> bool;
    fn has_f(&self, pattern: &str, flags: u32) -> bool;
    fn cap(&self, pattern: &str) -> Option<Caps<'_>>;
    fn cap_f(&self, pattern: &str, flags: u32) -> Option<Caps<'_>>;
    fn sub(&self, pattern: &str, with: &str) -> String;
    fn gsub(&self, pattern: &str, with: &str) -> String;
}

fn fixed(pattern: &str, flags: u32) -> Rc<Regex> {
    re(pattern, flags).unwrap_or_else(|| panic!("invalid built-in pattern {pattern:?}"))
}

/// Expand `$1`-style references in a fixed replacement.
fn expand(template: &str, m: &Caps<'_>) -> String {
    let mut out = String::new();
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '$'
            && let Some(d) = chars.peek().and_then(|d| d.to_digit(10))
        {
            chars.next();
            out.push_str(m.str(d as usize));
            continue;
        }
        out.push(c);
    }
    out
}

impl Match for str {
    fn has(&self, pattern: &str) -> bool {
        fixed(pattern, 0).is_match(self)
    }
    fn has_f(&self, pattern: &str, flags: u32) -> bool {
        fixed(pattern, flags).is_match(self)
    }
    fn cap(&self, pattern: &str) -> Option<Caps<'_>> {
        fixed(pattern, 0).find(self)
    }
    fn cap_f(&self, pattern: &str, flags: u32) -> Option<Caps<'_>> {
        fixed(pattern, flags).find(self)
    }
    fn sub(&self, pattern: &str, with: &str) -> String {
        fixed(pattern, 0)
            .replace(self, false, |m| expand(with, m))
            .0
    }
    fn gsub(&self, pattern: &str, with: &str) -> String {
        fixed(pattern, 0).replace(self, true, |m| expand(with, m)).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_rules_and_captures() {
        assert!("Jürgen".has(r"^\w+$"));
        let m = "a@b".cap(r"(\w)@(x)?").unwrap();
        assert_eq!((m.str(1), m.get(2)), ("a", None));
        assert_eq!("a.b.c".gsub(r"\.", "-"), "a-b-c");
        assert_eq!("ab".gsub(r"x*", "-"), "-a-b-");
    }

    #[test]
    fn limit_errors_retry_instead_of_failing() {
        let r = re(r"^(?:(?:a|aa)*c|(a+)b)", 0).unwrap();
        let text = format!("{}b", "a".repeat(38));
        assert_eq!(r.find(&text).unwrap().str(1).len(), 38);
    }
}
