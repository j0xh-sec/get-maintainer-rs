// SPDX-License-Identifier: GPL-2.0-only
//! The MAINTAINERS model (`@typevalue`), file location and pattern
//! matching.
use crate::cli::{Options, lines_of};
use crate::perl::{self, Opened, Reader};
use crate::perlre;
use crate::regex::{self, Match};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::ffi::OsStrExt;

/// One recorded line for `--self-test`.
pub struct SelfTestLine {
    pub file: String,
    pub linenr: usize,
    pub line: String,
}

pub struct Maintainers {
    /// `@typevalue`.
    pub tv: Vec<String>,
    /// For type lines: the type letter and the value.
    parsed: Vec<Option<(char, String)>>,
    /// `find_starting_index` and `find_ending_index` for every index.
    start: Vec<usize>,
    end: Vec<usize>,
    /// For F:/X: values, the literal prefix every match must start with.
    prefix: Vec<String>,
    /// `%keyword_hash`.
    pub keywords: BTreeMap<usize, String>,
    pub self_test: Vec<SelfTestLine>,
}

/// `m/^([A-Z]):\s*(.*)/` on a line without its newline. Perl's `\s` on
/// decoded text is the Unicode White_Space property, as is
/// `char::is_whitespace`; `.` stops at a newline.
pub fn type_line(line: &str) -> Option<(char, String)> {
    let bytes = line.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_uppercase() || bytes[1] != b':' {
        return None;
    }
    let value = line[2..].trim_start_matches(char::is_whitespace);
    let value = value.split('\n').next().unwrap_or("");
    Some((bytes[0] as char, value.to_owned()))
}

/// `/^\s*$/ || /^\s*\#/`: a blank or comment line.
fn blank_or_comment(line: &str) -> bool {
    let rest = line.trim_start_matches(char::is_whitespace);
    rest.is_empty() || rest.starts_with('#')
}

/// The leading text an anchored regex must match literally: characters up
/// to the first metacharacter, with escaped punctuation unescaped.
fn literal_prefix(pattern: &str) -> String {
    let mut out = String::new();
    // `^a|b` also matches "b" anywhere, so alternation disables the filter.
    if pattern.contains('|') {
        return out;
    }
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.peek() {
                Some(&n) if !n.is_alphanumeric() => {
                    out.push(n);
                    chars.next();
                }
                _ => break,
            },
            '.' | '*' | '?' | '+' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '^' | '$' => {
                // A quantifier may apply to the previous character.
                if matches!(c, '*' | '?' | '+' | '{') {
                    out.pop();
                }
                break;
            }
            _ => out.push(c),
        }
    }
    out
}

/// Whether a rewritten F:/X: pattern could fail to compile. Upstream's
/// rewriting produces only `\.`, `.`, `.*` and `(?:.*)`; anything else
/// that is special in a regex came from the entry itself. Only such
/// patterns (a few dozen in the kernel's MAINTAINERS) need a compile check.
fn may_not_compile(pattern: &str) -> bool {
    let plain = pattern.replace("(?:.*)", "").replace("\\.", "");
    // A raw `*` or `?` is always upstream's own `.*` or `.`.
    plain.contains(|c| {
        matches!(
            c,
            '\\' | '(' | ')' | '[' | ']' | '{' | '}' | '+' | '|' | '^' | '$'
        )
    })
}

/// Rewrite an F:/X: glob as upstream does, including the directory test.
pub fn rewrite_pattern(value: &str) -> String {
    let mut v = glob_to_regex(value);
    if perl::is_dir(&v) {
        add_slash(&mut v);
    }
    v
}

/// `s@([^/])$@$1/@`: a trailing slash after a final non-slash.
fn add_slash(v: &mut String) {
    if !v.is_empty() && !v.ends_with('/') {
        v.push('/');
    }
}

/// Upstream's `-d` test for many paths at once. Each test is independent,
/// and the read loop that runs them ends with an end-of-file read that
/// leaves errno at 0, so they may run on several threads.
fn are_dirs(paths: &[&str]) -> Vec<bool> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    if threads == 1 || paths.len() < 512 {
        return paths.iter().map(|p| perl::is_dir(p)).collect();
    }
    let chunk = paths.len().div_ceil(threads);
    std::thread::scope(|scope| {
        let parts: Vec<_> = paths
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || part.iter().map(|p| perl::is_dir(p)).collect::<Vec<_>>())
            })
            .collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().expect("directory test thread"))
            .collect()
    })
}

/// The glob-to-regex substitutions of upstream's F:/X: handling.
fn glob_to_regex(value: &str) -> String {
    // One pass of upstream's five substitutions: `.` to `\.`, `**` to
    // `(?:.*)`, `*` to `.*`, `?` to `.`. (A NUL in the value is not
    // possible: MAINTAINERS is text and NUL ends no line.)
    let mut v = String::with_capacity(value.len() + 8);
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '.' => v.push_str(r"\."),
            '*' if chars.peek() == Some(&'*') => {
                chars.next();
                v.push_str("(?:.*)");
            }
            '*' => v.push_str(".*"),
            '?' => v.push('.'),
            '\u{0}' => v.push_str("(?:.*)"),
            c => v.push(c),
        }
    }
    v
}

impl Maintainers {
    fn empty() -> Self {
        Self {
            tv: Vec::new(),
            parsed: Vec::new(),
            start: Vec::new(),
            end: Vec::new(),
            prefix: Vec::new(),
            keywords: BTreeMap::new(),
            self_test: Vec::new(),
        }
    }

    /// `read_all_maintainer_files`.
    pub fn read(opt: &Options) -> Self {
        let mut path = "./MAINTAINERS".to_owned();
        if let Some(p) = &opt.maintainer_path {
            path = expand_tilde(p);
        }
        let mut files = Vec::new();
        if perl::is_dir(&path) {
            if !path.ends_with('/') {
                path.push('/');
            }
            if opt.find_maintainer_files {
                find(path.trim_end_matches('/'), &mut files);
            } else {
                match fs::read_dir(std::ffi::OsStr::from_bytes(path.as_bytes())) {
                    Ok(dir) => {
                        for entry in dir.flatten() {
                            let name =
                                String::from_utf8_lossy(entry.file_name().as_bytes()).into_owned();
                            if !name.starts_with('.') {
                                files.push(format!("{path}{name}"));
                            }
                        }
                    }
                    Err(e) => {
                        perl::set_errno(e.raw_os_error().unwrap_or(2));
                        perl::die(&format!("{}\n", perl::errno_text()));
                    }
                }
            }
        } else if perl::is_file(&path) {
            files.push(path.clone());
        } else {
            perl::die(&format!(
                "{}: MAINTAINER file not found '{path}'\n",
                perl::program()
            ));
        }
        if files.is_empty() {
            perl::die(&format!(
                "{}: No MAINTAINER files found in '{path}'\n",
                perl::program()
            ));
        }
        let mut m = Self::empty();
        let self_test = opt.self_test.is_some();
        for file in &files {
            m.read_file(file, self_test);
        }
        m.index();
        m
    }

    /// `read_maintainer_file`.
    fn read_file(&mut self, file: &str, self_test: bool) {
        // Every record ends with `$i++`.
        let reader = Reader::handle(370, |_| 399, "$maint");
        let text = match perl::read_text(file, reader) {
            Opened::Text(t) => t,
            Opened::Failed => perl::die(&format!(
                "{}: Can't open MAINTAINERS file '{file}': {}\n",
                perl::program(),
                perl::errno_text()
            )),
        };
        let mut patterns = Vec::new();
        for (i, raw) in lines_of(&text).into_iter().enumerate() {
            let line = raw.strip_suffix('\n').unwrap_or(raw);
            if let Some((kind, value)) = type_line(line) {
                let value = match kind {
                    'F' | 'X' => {
                        patterns.push(self.tv.len());
                        glob_to_regex(&value)
                    }
                    'K' => {
                        self.keywords.insert(self.tv.len(), value.clone());
                        value
                    }
                    _ => value,
                };
                self.tv.push(format!("{kind}:{value}"));
                self.parsed.push(Some((kind, value)));
            } else if !blank_or_comment(line) {
                self.tv.push(line.to_owned());
                self.parsed.push(None);
            }
            if self_test {
                self.self_test.push(SelfTestLine {
                    file: file.to_owned(),
                    linenr: i + 1,
                    line: line.to_owned(),
                });
            }
        }
        self.add_directory_slashes(&patterns);
        // The loop ends with the read that returns end of file.
        perl::set_errno(0);
    }

    /// The `-d $value` step of upstream's F:/X: handling, for the
    /// patterns at these `tv` indexes.
    fn add_directory_slashes(&mut self, at: &[usize]) {
        let values: Vec<&str> = at
            .iter()
            .map(|&i| self.parsed[i].as_ref().map_or("", |(_, v)| v.as_str()))
            .collect();
        let dirs = are_dirs(&values);
        for (&i, is_dir) in at.iter().zip(dirs) {
            if let (true, Some((kind, v))) = (is_dir, self.parsed[i].as_mut()) {
                add_slash(v);
                self.tv[i] = format!("{kind}:{v}");
            }
        }
    }

    fn index(&mut self) {
        // `parsed` was filled with `tv` while reading: `type_line` of a
        // stored "T:value" line gives back (T, value).
        debug_assert_eq!(self.parsed.len(), self.tv.len());
        let n = self.tv.len();
        self.start = vec![0; n];
        self.end = vec![n; n];
        // The backwards walk stops at a non-type line or at index 0.
        let mut last_non_type = 0;
        for i in 0..n {
            if self.parsed[i].is_none() {
                last_non_type = i;
                self.start[i] = i;
            } else {
                self.start[i] = last_non_type;
            }
        }
        let mut next_non_type = n;
        for i in (0..n).rev() {
            if self.parsed[i].is_none() {
                next_non_type = i;
                self.end[i] = i;
            } else {
                self.end[i] = next_non_type;
            }
        }
        self.prefix = self
            .parsed
            .iter()
            .map(|p| match p {
                // A pattern that does not compile must still be tried, so
                // that matching dies where upstream does.
                Some(('F' | 'X', v))
                    if !may_not_compile(v) || perlre::compiles(&format!("^{v}"), 0) =>
                {
                    literal_prefix(v)
                }
                _ => String::new(),
            })
            .collect();
    }

    pub fn len(&self) -> usize {
        self.tv.len()
    }

    pub fn parsed(&self, i: usize) -> Option<&(char, String)> {
        self.parsed[i].as_ref()
    }

    /// `find_first_section`.
    pub fn first_section(&self) -> usize {
        self.parsed
            .iter()
            .position(Option::is_some)
            .unwrap_or(self.tv.len())
    }

    /// `find_starting_index`.
    pub fn start(&self, i: usize) -> usize {
        if i >= self.tv.len() { i } else { self.start[i] }
    }

    /// `find_ending_index`.
    pub fn end(&self, i: usize) -> usize {
        if i >= self.tv.len() { i } else { self.end[i] }
    }

    /// `get_section_name`.
    pub fn section_name(&self, i: usize) -> &str {
        &self.tv[self.start(i)]
    }

    /// `get_subsystem_name`, truncated to 50 characters.
    pub fn subsystem_name(&self, i: usize) -> String {
        let name = &self.tv[self.start(i)];
        if name.chars().count() > 50 {
            let cut: String = name.chars().take(47).collect();
            format!("{}...", cut.sub(r"\s*$", ""))
        } else {
            name.clone()
        }
    }

    /// `file_match_pattern` for the F:/X: line at index `i`.
    pub fn matches(&self, file: &str, i: usize) -> bool {
        if !file.starts_with(self.prefix[i].as_str()) {
            return false;
        }
        let Some((_, pattern)) = &self.parsed[i] else {
            return false;
        };
        file_match_pattern(file, pattern)
    }
}

/// `file_match_pattern`. Upstream compiles the pattern at line 1070 for
/// directory patterns and 1074 for others.
pub fn file_match_pattern(file: &str, pattern: &str) -> bool {
    let line = if pattern.ends_with('/') { 1070 } else { 1074 };
    let r = perlre::compile(&format!("^{pattern}"), 0, line);
    if !r.is_match(file) {
        return false;
    }
    if pattern.ends_with('/') {
        return true;
    }
    file.matches('/').count() == pattern.matches('/').count() || pattern.contains("(?:")
}

/// `m/$value/x` for N: and K: entries, compiled at upstream line `line`.
pub fn regex_x(text: &str, pattern: &str, line: u32) -> bool {
    perlre::compile(pattern, regex::EXTENDED, line).is_match(text)
}

fn expand_tilde(path: &str) -> String {
    let Some(m) = path.cap(r"^~([^/]*)") else {
        return path.to_owned();
    };
    let user = m.str(1);
    let home = if !user.is_empty() {
        passwd_home(Some(user))
    } else {
        std::env::var("HOME")
            .ok()
            .filter(|h| !h.is_empty())
            .or_else(|| std::env::var("LOGDIR").ok().filter(|h| !h.is_empty()))
            .unwrap_or_else(|| passwd_home(None))
    };
    format!("{home}{}", &path[m.end()..])
}

/// The home directory from /etc/passwd for a user name or the current uid.
fn passwd_home(user: Option<&str>) -> String {
    let uid = fs::metadata("/proc/self")
        .ok()
        .map(|m| std::os::unix::fs::MetadataExt::uid(&m));
    let Ok(text) = fs::read_to_string("/etc/passwd") else {
        return String::new();
    };
    for line in text.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        if fields.len() < 6 {
            continue;
        }
        let hit = match user {
            Some(u) => fields[0] == u,
            None => uid.is_some_and(|id| fields[2].parse::<u32>().ok() == Some(id)),
        };
        if hit {
            return fields[5].to_owned();
        }
    }
    String::new()
}

/// File::Find over `dir`: files first in readdir order, then directories,
/// pruning entries named `.git`.
fn find(dir: &str, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(std::ffi::OsStr::from_bytes(dir.as_bytes())) else {
        return;
    };
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let name = String::from_utf8_lossy(entry.file_name().as_bytes()).into_owned();
        if name == ".git" {
            continue;
        }
        let full = format!("{dir}/{name}");
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if is_dir {
            subdirs.push(full);
        } else if full.ends_with("/MAINTAINERS") && perl::is_file(&full) {
            out.push(full);
        }
    }
    for sub in subdirs {
        find(&sub, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes() {
        assert_eq!(literal_prefix(r"drivers/net/"), "drivers/net/");
        assert_eq!(
            literal_prefix(r"include/linux/demo\.h"),
            "include/linux/demo.h"
        );
        assert_eq!(literal_prefix(r"drivers/demo/odd.*\.c"), "drivers/demo/odd");
        assert_eq!(literal_prefix(r"tools/(?:.*)/demo\.c"), "tools/");
        assert_eq!(literal_prefix(r"a+b"), "");
        assert_eq!(literal_prefix(r"ab|cd"), "");
    }
}
