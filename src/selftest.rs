// SPDX-License-Identifier: GPL-2.0-only
//! `--self-test`.
use crate::maintainers::rewrite_pattern;
use crate::perl;
use crate::perlre;
use crate::regex::Match;
use crate::select::State;
use std::process::{Command, Stdio};

/// Run a checker quietly; true when it exits 0. Sets `$?` like backticks.
fn probe(argv: &[String]) -> bool {
    let status = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    perl::set_errno(0);
    match status {
        Ok(s) => {
            use std::os::unix::process::ExitStatusExt;
            perl::set_child_status(s.into_raw());
            s.success()
        }
        Err(_) => {
            perl::set_child_status(127 << 8);
            false
        }
    }
}

fn wget(url: &str) -> bool {
    let mut argv: Vec<String> = [
        "wget",
        "--spider",
        "-q",
        "--no-check-certificate",
        "--timeout",
        "10",
        "--tries",
        "1",
    ]
    .map(String::from)
    .to_vec();
    argv.extend(url.split_ascii_whitespace().map(String::from));
    probe(&argv)
}

impl State {
    pub fn self_test(&mut self) {
        let which = self.opt.self_test.clone().unwrap_or_default();
        let wants = |name: &str| which.is_empty() || which.has(&format!(r"\b{name}\b"));
        let lsfiles = self.vcs_list_files("./");
        let mut good: Vec<String> = Vec::new();
        let mut bad: Vec<String> = Vec::new();
        let mut headers: Vec<String> = Vec::new();
        let info: Vec<(String, usize, String)> = self
            .m
            .self_test
            .iter()
            .map(|x| (x.file.clone(), x.linenr, x.line.clone()))
            .collect();
        let mut out = String::new();
        for (index, (file, linenr, line)) in info.iter().enumerate() {
            let next = index + 1;
            if wants("sections")
                && line.has(r"^\S[^:]")
                && info.get(next).is_some_and(|n| n.2.has(r"^([A-Z]):\s*\S"))
            {
                if headers.iter().any(|h| h.starts_with(line.as_str())) {
                    out.push_str(&format!(
                        "{file}:{linenr}: warning: duplicate section header\t{line}\n"
                    ));
                } else {
                    headers.push(line.clone());
                }
                let (mut has_s, mut has_f, mut has_ml) = (false, false, false);
                let mut status = String::new();
                let mut n = next;
                while let Some(m) = info.get(n).and_then(|x| x.2.cap(r"^([A-Z]):\s*(\S.*)")) {
                    match m.str(1) {
                        "S" => {
                            has_s = true;
                            status = m.str(2).to_owned();
                        }
                        "F" | "N" => has_f = true,
                        "M" | "R" | "L" => has_ml = true,
                        _ => {}
                    }
                    n += 1;
                }
                if !has_ml && !status.has_f("orphan|obsolete", crate::regex::CASELESS) {
                    out.push_str(&format!(
                        "{file}:{linenr}: warning: section without email address\t{line}\n"
                    ));
                }
                if !has_s {
                    out.push_str(&format!(
                        "{file}:{linenr}: warning: section without status \t{line}\n"
                    ));
                }
                if !has_f {
                    out.push_str(&format!(
                        "{file}:{linenr}: warning: section without file pattern\t{line}\n"
                    ));
                }
            }
            let Some(m) = line.cap(r"^([A-Z]):\s*(.*)") else {
                continue;
            };
            let (kind, value) = (m.str(1).to_owned(), m.str(2).to_owned());
            let cached = |v: &str, list: &[String]| list.iter().any(|x| x == v);
            if (kind == "F" || kind == "X") && wants("patterns") {
                let pattern = rewrite_pattern(&value);
                // grep(m@^$value@, @lsfiles) compiles only for a first element.
                let found = !lsfiles.is_empty() && {
                    let r = perlre::compile(&format!("^{pattern}"), 0, 771);
                    lsfiles.iter().any(|f| r.is_match(f))
                };
                if !found {
                    out.push_str(&format!(
                        "{file}:{linenr}: warning: no file matches\t{line}\n"
                    ));
                }
            } else if (kind == "W" || kind == "Q" || kind == "B")
                && value.has("^https?:")
                && wants("links")
            {
                if cached(&value, &good) {
                    continue;
                }
                let is_bad = if cached(&value, &bad) {
                    true
                } else if wget(&value) {
                    good.push(value.clone());
                    false
                } else {
                    bad.push(value.clone());
                    true
                };
                if is_bad {
                    out.push_str(&format!(
                        "{file}:{linenr}: warning: possible bad link\t{line}\n"
                    ));
                }
            } else if kind == "T" && wants("scm") {
                if cached(&value, &good) {
                    continue;
                }
                let mut is_bad = false;
                if cached(&value, &bad) {
                    is_bad = true;
                } else if !value.has(r"^(?:git|quilt|hg)\s+\S") {
                    out.push_str(&format!(
                        "{file}:{linenr}: warning: malformed entry\t{line}\n"
                    ));
                } else if let Some(g) = value.cap(r"^git\s+(\S+)(\s+([^\(]+\S+))?") {
                    let mut argv: Vec<String> = ["git", "ls-remote", "--exit-code", "-h", g.str(1)]
                        .map(String::from)
                        .to_vec();
                    argv.extend(g.str(3).split_ascii_whitespace().map(String::from));
                    if probe(&argv) {
                        good.push(value.clone());
                    } else {
                        bad.push(value.clone());
                        is_bad = true;
                    }
                } else if let Some(u) = value.cap(r"^(?:quilt|hg)\s+(https?:\S+)") {
                    if wget(u.str(1)) {
                        good.push(value.clone());
                    } else {
                        bad.push(value.clone());
                        is_bad = true;
                    }
                }
                if is_bad {
                    out.push_str(&format!(
                        "{file}:{linenr}: warning: possible bad link\t{line}\n"
                    ));
                }
            }
        }
        crate::print(&out);
    }
}
