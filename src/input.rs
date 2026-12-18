// SPDX-License-Identifier: GPL-2.0-only
//! Input classification and patch parsing.
use crate::maintainers::regex_x;
use crate::perl::{self, Opened, Reader};
use crate::regex::Match;
use crate::select::State;
use std::io::Read;

const STDIN: &str = "&STDIN";

impl State {
    /// Process the file arguments (line 548).
    pub fn read_inputs(&mut self, args: Vec<String>, cur_path: &str) {
        let args = if args.is_empty() {
            vec![STDIN.to_owned()]
        } else {
            args
        };
        for arg in args {
            let mut file = arg.clone();
            if file != STDIN {
                file = perl::canonpath(&file);
                if perl::is_dir(&file) {
                    file = file.sub("([^/])$", "$1/");
                } else if !perl::is_file(&file) {
                    perl::die(&format!("{}: file '{file}' not found\n", perl::program()));
                }
            }
            if self.opt.from_filename
                && self.vcs_exists() != crate::vcs::Kind::None
                && self.vcs_file_exists(&file) == 0
            {
                perl::warn(&format!(
                    "{}: file '{file}' not found in version control {}\n",
                    perl::program(),
                    perl::errno_text()
                ));
            }
            if self.opt.from_filename || (file != STDIN && self.vcs_file_exists(&file) != 0) {
                let mut f = file.clone();
                if let Some(rest) = f.strip_prefix(cur_path) {
                    f = rest.to_owned();
                }
                if let Some(rest) = f.strip_prefix("./") {
                    f = rest.to_owned();
                }
                self.files.push(f.clone());
                if f != "MAINTAINERS"
                    && perl::is_file(&f)
                    && self.opt.keywords
                    && self.opt.keywords_in_file
                {
                    let reader = Reader::slurp(572);
                    let text = match perl::read_text(&f, reader) {
                        Opened::Text(t) => t,
                        Opened::Failed => perl::die(&format!(
                            "{}: Can't open {f}: {}\n",
                            perl::program(),
                            perl::errno_text()
                        )),
                    };
                    let keywords: Vec<(usize, String)> = self
                        .m
                        .keywords
                        .iter()
                        .map(|(k, v)| (*k, v.clone()))
                        .collect();
                    for (line, pattern) in keywords {
                        if regex_x(&text, &pattern, 575) {
                            self.keyword_tvi.push(line.to_string());
                        }
                    }
                }
            } else {
                self.read_patch(&file, &arg);
            }
        }
        self.file_emails = perl::uniq(std::mem::take(&mut self.file_emails));
        self.fixes = perl::uniq(std::mem::take(&mut self.fixes));
    }

    fn read_patch(&mut self, file: &str, _arg: &str) {
        let count_before = self.files.len();
        // Every record ends at the `if` chain: branches either declare a
        // `my` variable or hold no statement of their own.
        let reader = Reader::handle(594, |_| 596, "$patch");
        let text = if file == STDIN {
            let mut bytes = Vec::new();
            let _ = std::io::stdin().read_to_end(&mut bytes);
            perl::set_errno(0);
            perl::decode(&bytes, reader)
        } else {
            // Two-argument open ignores surrounding whitespace in the name.
            let name = file.trim_matches(|c: char| c.is_ascii_whitespace());
            match perl::read_text(name, reader) {
                Opened::Text(t) => t,
                Opened::Failed => perl::die(&format!(
                    "{}: Can't open {file}: {}\n",
                    perl::program(),
                    perl::errno_text()
                )),
            }
        };
        let mut prefix = String::new();
        let mut lastfile = String::new();
        let keywords: Vec<(usize, String)> = self
            .m
            .keywords
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        // Inside the loop errno is what the open left (the terminal test
        // fails with ENOTTY); only the final end-of-file read resets it.
        let after_read = perl::errno();
        perl::set_errno(perl::ENOTTY);
        for (record, line) in crate::cli::lines_of(&text).into_iter().enumerate() {
            // Perl's own messages in this loop name `<$patch> line $.`.
            perl::set_last_read(Some(("$patch", record + 1)));
            if let Some(m) = line.cap(r"^ mode change [0-7]+ => [0-7]+ (\S+)\s*$") {
                self.files.push(m.str(1).to_owned());
            } else if let Some(m) = line.cap(r"^rename (?:from|to) (\S+)\s*$") {
                self.files.push(m.str(1).to_owned());
            } else if let Some(m) = line.cap(r"^diff --git a/(\S+) b/(\S+)\s*$") {
                self.files.push(m.str(1).to_owned());
                self.files.push(m.str(2).to_owned());
            } else if let Some(m) = line.cap(r"^Fixes:\s+([0-9a-fA-F]{6,40})") {
                if self.opt.fixes {
                    self.fixes.push(m.str(1).to_owned());
                }
            } else if let Some(m) = line
                .cap(r"^\+\+\+\s+(\S+)")
                .or_else(|| line.cap(r"^---\s+(\S+)"))
            {
                let name = m.str(1).sub(r"^[^/]*/", "").sub(r"\n", "");
                lastfile = name.clone();
                self.files.push(name);
                prefix = "^[+-].*".into();
            } else if let Some(m) = line.cap(r"^@@ -(\d+),(\d+)") {
                if self.opt.git_blame {
                    self.range
                        .push(format!("{lastfile}:{}:{}", m.str(1), m.str(2)));
                }
            } else if self.opt.keywords {
                for (index, pattern) in &keywords {
                    if regex_x(line, &format!("{prefix}{pattern}"), 622) {
                        self.keyword_tvi.push(index.to_string());
                    }
                }
            }
        }
        // close($patch) resets `$.`.
        perl::set_last_read(None);
        perl::set_errno(after_read);
        if count_before == self.files.len() {
            perl::warn(&format!(
                "{}: file '{file}' doesn't appear to be a patch.  Add -f to options?\n",
                perl::program()
            ));
        }
        self.files = perl::sort_and_uniq(std::mem::take(&mut self.files));
    }
}
