// SPDX-License-Identifier: GPL-2.0-only
//! Git and Mercurial integration. Upstream builds shell strings; this port
//! runs the same programs with argument vectors, splitting interpolated
//! values on whitespace as the shell would.
use crate::email::{format_email, parse_email};
use crate::perl::{self, Reader};
use crate::perlre;
use crate::regex::{self, Match, re};
use crate::select::State;
use std::process::{Command, Stdio};

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Kind {
    #[default]
    None,
    Git,
    Hg,
}

#[derive(Default)]
pub struct Vcs {
    /// `%VCS_cmds` after the last `vcs_exists`.
    pub kind: Kind,
    /// `$vcs_used`.
    pub used: Kind,
    printed_novcs: bool,
}

const GIT_FORMAT_BODY: &str =
    "--format=GitCommit: %H%nGitAuthor: %an <%ae>%nGitDate: %aD%nGitSubject: %s%n%b%n";
const GIT_FORMAT: &str =
    "--format=GitCommit: %H%nGitAuthor: %an <%ae>%nGitDate: %aD%nGitSubject: %s%n";

/// Shell word splitting of an interpolated value.
fn words(text: &str) -> Vec<String> {
    text.split_ascii_whitespace().map(str::to_owned).collect()
}

impl Kind {
    fn commit_pattern(self) -> &'static str {
        if self == Kind::Hg {
            "^HgCommit: ([0-9a-f]{40,40})"
        } else {
            "^GitCommit: ([0-9a-f]{40,40})"
        }
    }
    fn author_pattern(self) -> &'static str {
        if self == Kind::Hg {
            "^HgAuthor: (.*)"
        } else {
            "^GitAuthor: (.*)"
        }
    }
    fn subject_pattern(self) -> &'static str {
        if self == Kind::Hg {
            "^HgSubject: (.*)"
        } else {
            "^GitSubject: (.*)"
        }
    }
    fn blame_commit_pattern(self) -> &'static str {
        if self == Kind::Hg {
            "^([ 0-9a-f]+):"
        } else {
            "^([0-9a-f]+) "
        }
    }
}

impl State {
    /// `vcs_exists`.
    pub fn vcs_exists(&mut self) -> Kind {
        if !perl::which("git").is_empty() && perl::exists(".git") {
            self.vcs.kind = Kind::Git;
            return Kind::Git;
        }
        if !perl::which("hg").is_empty() && perl::is_dir(".hg") {
            self.vcs.kind = Kind::Hg;
            return Kind::Hg;
        }
        self.vcs.kind = Kind::None;
        if !self.vcs.printed_novcs && self.opt.email_git {
            let p = perl::program();
            perl::warn(&format!(
                "{p}: No supported VCS found.  Add --nogit to options?\n\
                 Using a git repository produces better results.\n\
                 Try Linus Torvalds' latest git repository using:\n\
                 git clone git://git.kernel.org/pub/scm/linux/kernel/git/torvalds/linux.git\n"
            ));
            self.vcs.printed_novcs = true;
        }
        Kind::None
    }

    /// Run a command as backticks do and return its lines: errno becomes 0
    /// and `$?` the wait status. Git output has leading whitespace removed
    /// from every line.
    fn execute(&self, argv: &[String], merge_stderr: bool) -> Vec<String> {
        let kind = self.vcs.kind;
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..]);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped());
        cmd.stderr(if merge_stderr {
            Stdio::piped()
        } else {
            Stdio::inherit()
        });
        let output = cmd.output();
        perl::set_errno(0);
        let Ok(output) = output else {
            perl::set_child_status(127 << 8);
            return vec![];
        };
        use std::os::unix::process::ExitStatusExt;
        perl::set_child_status(output.status.into_raw());
        let mut bytes = output.stdout;
        if merge_stderr {
            bytes.extend_from_slice(&output.stderr);
        }
        let line = if kind == Kind::Hg { 1651 } else { 1640 };
        let reader = Reader::command(line);
        let mut text = perl::decode(&bytes, reader);
        if kind != Kind::Hg {
            text = re(r"^\s*", regex::MULTILINE)
                .expect("strip")
                .replace(&text, true, |_| String::new())
                .0;
        }
        perl::split_keep(&text, '\n')
    }

    fn signers_cmd(&self, file: &str) -> Vec<String> {
        let mut v: Vec<String> = match self.vcs.kind {
            Kind::Hg => {
                let mut v = vec!["hg".into(), "log".into()];
                v.extend(words(&format!("--date={}", self.opt.hg_since)));
                v.push(
                    r"--template=HgCommit: {node}\nHgAuthor: {author}\nHgSubject: {desc}\n".into(),
                );
                v.push("--".into());
                v
            }
            _ => {
                let mut v = vec![
                    "git".into(),
                    "log".into(),
                    "--no-color".into(),
                    "--follow".into(),
                ];
                v.extend(words(&format!("--since={}", self.opt.git_since)));
                v.extend([
                    "--numstat".into(),
                    "--no-merges".into(),
                    GIT_FORMAT_BODY.into(),
                    "--".into(),
                ]);
                v
            }
        };
        v.extend(words(file));
        v
    }

    fn commit_signers_cmd(&self, commit: &str) -> Vec<String> {
        let mut v: Vec<String> = match self.vcs.kind {
            Kind::Hg => vec![
                "hg".into(),
                "log".into(),
                r"--template=HgSubject: {desc}\n".into(),
                "-r".into(),
            ],
            _ => vec![
                "git".into(),
                "log".into(),
                "--no-color".into(),
                "--numstat".into(),
                GIT_FORMAT_BODY.into(),
                "-1".into(),
            ],
        };
        v.extend(words(commit));
        v
    }

    fn commit_author_cmd(&self, commit: &str) -> Vec<String> {
        let mut v: Vec<String> = match self.vcs.kind {
            Kind::Hg => vec![
                "hg".into(),
                "log".into(),
                r"--template=HgCommit: {node}\nHgAuthor: {author}\nHgSubject: {desc|firstline}\n"
                    .into(),
                "-r".into(),
            ],
            _ => vec![
                "git".into(),
                "log".into(),
                "--no-color".into(),
                "--numstat".into(),
                GIT_FORMAT.into(),
                "-1".into(),
            ],
        };
        v.extend(words(commit));
        v
    }

    fn stat_pattern(&self, file: &str) -> String {
        format!(r"^(\d+)\t(\d+)\t{file}$")
    }

    /// `vcs_file_exists`: the number of output lines, or 0.
    pub fn vcs_file_exists(&mut self, file: &str) -> usize {
        let kind = self.vcs_exists();
        if kind == Kind::None {
            return 0;
        }
        let mut argv: Vec<String> = if kind == Kind::Hg {
            vec!["hg".into(), "files".into()]
        } else {
            vec!["git".into(), "ls-files".into()]
        };
        argv.extend(words(file));
        let lines = self.execute(&argv, true);
        if perl::child_status() != 0 {
            0
        } else {
            lines.len()
        }
    }

    /// `vcs_list_files` for the self-test.
    pub fn vcs_list_files(&mut self, path: &str) -> Vec<String> {
        let kind = self.vcs_exists();
        if kind == Kind::None {
            return vec!["0".into()];
        }
        let mut argv: Vec<String> = if kind == Kind::Hg {
            vec!["hg".into(), "manifest".into(), "-R".into()]
        } else {
            vec!["git".into(), "ls-files".into()]
        };
        argv.extend(words(path));
        let lines = self.execute(&argv, false);
        if perl::child_status() != 0 {
            vec![]
        } else {
            lines
        }
    }

    /// `extract_formatted_signatures`: (types, deduplicated signers).
    fn extract_signatures(&mut self, lines: &[String]) -> (Vec<String>, Vec<String>) {
        let types = lines.iter().map(|l| l.sub(r"\s*(.*):.*", "$1")).collect();
        let values: Vec<String> = lines
            .iter()
            .map(|l| l.sub(r"\s*.*:\s*(.+)\s*", "$1"))
            .collect();
        let signers = values.iter().map(|v| self.deduplicate_email(v)).collect();
        (types, signers)
    }

    /// `vcs_find_signers`: (commits, signers, authors, stats).
    fn find_signers(
        &mut self,
        argv: &[String],
        file: &str,
    ) -> (i64, Vec<String>, Vec<String>, Vec<String>) {
        let lines = self.execute(argv, false);
        let kind = self.vcs.kind;
        let commit_re = re(kind.commit_pattern(), 0).expect("commit");
        let author_re = re(kind.author_pattern(), 0).expect("author");
        // grep(/$stat_pattern/, @lines) compiles at line 1696 for its first
        // element only; the file name is part of the pattern.
        let stat_re =
            (!lines.is_empty()).then(|| perlre::compile(&self.stat_pattern(file), 0, 1696));
        let sig_re = re(&format!(r"^[ \t]*{}.*@.*$", self.signature_pattern), 0);
        let commits = lines.iter().filter(|l| commit_re.is_match(l)).count() as i64;
        let authors: Vec<String> = lines
            .iter()
            .filter(|l| author_re.is_match(l))
            .cloned()
            .collect();
        let mut signatures: Vec<String> = lines
            .iter()
            .filter(|l| sig_re.as_ref().is_some_and(|r| r.is_match(l)))
            .cloned()
            .collect();
        let stats: Vec<String> = lines
            .iter()
            .filter(|l| stat_re.as_ref().is_some_and(|r| r.is_match(l)))
            .cloned()
            .collect();
        if signatures.is_empty() {
            return (0, signatures, authors, stats);
        }
        if self.opt.interactive {
            self.save_commits_by_author(&lines);
            self.save_commits_by_signer(&lines);
        }
        if !self.opt.git_chief_penguins {
            signatures.retain(|s| !s.has_f("(Linus Torvalds)", regex::CASELESS));
        }
        let (_, authors) = self.extract_signatures(&authors);
        let (_, signers) = self.extract_signatures(&signatures);
        (commits, signers, authors, stats)
    }

    /// `vcs_find_author`.
    fn find_author(&mut self, argv: &[String]) -> Vec<String> {
        let mut lines = self.execute(argv, false);
        if !self.opt.git_chief_penguins {
            lines.retain(|l| !l.has_f("(Linus Torvalds)", regex::CASELESS));
        }
        if lines.is_empty() {
            return lines;
        }
        let author_re = re(self.vcs.kind.author_pattern(), 0).expect("author");
        let authors = lines
            .iter()
            .filter_map(|l| author_re.find(l).map(|m| m.str(1).to_owned()))
            .map(|a| {
                let (n, ad) = parse_email(&a);
                format_email(&n, &ad, true)
            })
            .collect();
        if self.opt.interactive {
            self.save_commits_by_author(&lines);
            self.save_commits_by_signer(&lines);
        }
        authors
    }

    /// `vcs_save_commits`.
    fn save_commits(&self, argv: &[String]) -> Vec<String> {
        let lines = self.execute(argv, false);
        let r = re(self.vcs.kind.blame_commit_pattern(), 0).expect("blame");
        lines
            .iter()
            .filter_map(|l| r.find(l).map(|m| m.str(1).to_owned()))
            .collect()
    }

    /// `vcs_blame`.
    fn blame(&mut self, file: &str) -> Vec<String> {
        if !perl::is_file(file) {
            return vec![];
        }
        let hg = self.vcs.kind == Kind::Hg;
        let blame_file = |f: &str| -> Vec<String> {
            let mut v: Vec<String> = if hg {
                vec!["hg".into(), "blame".into(), "-n".into()]
            } else {
                vec!["git".into(), "blame".into(), "-l".into()]
            };
            v.extend(words(f));
            v
        };
        let ranges: Vec<(String, String, String)> = self
            .range
            .iter()
            .filter_map(|r| {
                r.cap(r"(.+):(.+):(.+)")
                    .map(|m| (m.str(1).into(), m.str(2).into(), m.str(3).into()))
            })
            .collect();
        let mut commits = Vec::new();
        if !self.range.is_empty() && hg {
            let all = self.save_commits(&blame_file(file));
            for (f, start, length) in &ranges {
                if f != file {
                    continue;
                }
                let (start, length) = (perl_num(start), perl_num(length));
                let mut i = start;
                while i < start + length {
                    commits.push(all.get(i as usize).cloned().unwrap_or_default());
                    i += 1;
                }
            }
        } else if !self.range.is_empty() {
            for (f, start, length) in &ranges {
                if f != file {
                    continue;
                }
                let mut argv: Vec<String> =
                    vec!["git".into(), "blame".into(), "-l".into(), "-L".into()];
                argv.extend(words(&format!("{start},+{length}")));
                argv.extend(words(file));
                commits.extend(self.save_commits(&argv));
            }
        } else {
            commits = self.save_commits(&blame_file(file));
        }
        commits.into_iter().map(|c| c.gsub(r"^\^", "")).collect()
    }

    /// `vcs_assign`.
    pub fn vcs_assign(&mut self, role: &str, divisor: i64, lines: Vec<String>) {
        if lines.is_empty() {
            return;
        }
        let mut divisor = divisor;
        if divisor <= 0 {
            perl::warn(&format!("Bad divisor in main::vcs_assign: {divisor}\n"));
            divisor = 1;
        }
        let mut lines: Vec<String> = lines.iter().map(|l| self.mailmap.map(l)).collect();
        if lines.is_empty() {
            return;
        }
        lines.sort();
        let mut counts: Vec<(String, i64)> = Vec::new();
        for line in lines {
            match counts.last_mut() {
                Some((l, n)) if *l == line => *n += 1,
                _ => counts.push((line, 1)),
            }
        }
        // Upstream ties fall to Perl's hash order; sorted order is used here.
        counts.sort_by_key(|c| std::cmp::Reverse(c.1));
        let mut count = 0i64;
        for (line, sign_offs) in counts {
            let percent = (sign_offs as f64 * 100.0 / divisor as f64).min(100.0);
            if self.ignored(&line) {
                continue;
            }
            count += 1;
            if sign_offs < self.opt.git_min_signatures
                || count > self.opt.git_max_maintainers
                || percent < self.opt.git_min_percent as f64
            {
                break;
            }
            self.push_email_address(&line, "");
            if self.opt.rolestats {
                let role = format!("{role}:{sign_offs}/{divisor}={}%", perl::round0(percent));
                self.add_role(&line, &role);
            } else {
                self.add_role(&line, role);
            }
        }
    }

    /// `vcs_file_signoffs`.
    pub fn vcs_file_signoffs(&mut self, file: &str) {
        self.vcs.used = self.vcs_exists();
        if self.vcs.used == Kind::None {
            return;
        }
        let argv = self.signers_cmd(file);
        let (commits, signers, authors, stats) = self.find_signers(&argv, file);
        let signers: Vec<String> = signers.iter().map(|s| self.deduplicate_email(s)).collect();
        self.vcs_assign("commit_signer", commits, signers);
        self.vcs_assign("authored", commits, authors.clone());
        if authors.len() == stats.len() {
            let stat_re =
                (!stats.is_empty()).then(|| perlre::compile(&self.stat_pattern(file), 0, 2331));
            let parse = |s: &str| -> Option<(i64, i64)> {
                let m = stat_re.as_ref()?.find(s)?;
                Some((m.str(1).parse().unwrap_or(0), m.str(2).parse().unwrap_or(0)))
            };
            let (mut added, mut deleted) = (0, 0);
            for s in &stats {
                if let Some((a, d)) = parse(s) {
                    added += a;
                    deleted += d;
                }
            }
            let tmp = perl::uniq(authors.clone());
            let tmp: Vec<String> = tmp.iter().map(|a| self.deduplicate_email(a)).collect();
            let tmp = perl::uniq(tmp);
            let mut list_added = Vec::new();
            let mut list_deleted = Vec::new();
            for author in &tmp {
                let (mut auth_added, mut auth_deleted) = (0, 0);
                for (i, s) in stats.iter().enumerate() {
                    let dedup = self.deduplicate_email(&authors[i]);
                    if *author == dedup
                        && let Some((a, d)) = parse(s)
                    {
                        auth_added += a;
                        auth_deleted += d;
                    }
                }
                for _ in 0..auth_added {
                    list_added.push(author.clone());
                }
                for _ in 0..auth_deleted {
                    list_deleted.push(author.clone());
                }
            }
            self.vcs_assign("added_lines", added, list_added);
            self.vcs_assign("removed_lines", deleted, list_deleted);
        }
    }

    /// `vcs_file_blame`.
    pub fn vcs_file_blame(&mut self, file: &str) {
        self.vcs.used = self.vcs_exists();
        if self.vcs.used == Kind::None {
            return;
        }
        let all_commits = self.blame(file);
        let commits = perl::uniq(all_commits.clone());
        let total_commits = commits.len() as i64;
        let total_lines = all_commits.len() as i64;
        let hg = self.vcs.used == Kind::Hg;
        let mut signers = Vec::new();
        if self.opt.git_blame_signatures {
            if hg {
                let argv = self.commit_signers_cmd(&commits.join(" -r "));
                let (_, s, _, _) = self.find_signers(&argv, file);
                signers.extend(s);
            } else {
                for commit in &commits {
                    let argv = self.commit_signers_cmd(commit);
                    let (_, s, _, _) = self.find_signers(&argv, file);
                    signers.extend(s);
                }
            }
        }
        if self.opt.from_filename {
            if self.opt.rolestats {
                let mut blame_signers = Vec::new();
                if hg {
                    let mut sorted = perl::uniq(commits.clone());
                    sorted.sort();
                    let argv = self.commit_author_cmd(&sorted.join(" -r "));
                    let mut lines = self.execute(&argv, false);
                    if !self.opt.git_chief_penguins {
                        lines.retain(|l| !l.has_f("(Linus Torvalds)", regex::CASELESS));
                    }
                    if !lines.is_empty() {
                        let author_re = re(Kind::Hg.author_pattern(), 0).expect("author");
                        let authors: Vec<String> = lines
                            .iter()
                            .filter_map(|l| author_re.find(l).map(|m| m.str(1).to_owned()))
                            .collect();
                        let authors: Vec<String> =
                            authors.iter().map(|a| self.deduplicate_email(a)).collect();
                        if self.opt.interactive {
                            self.save_commits_by_author(&lines);
                            self.save_commits_by_signer(&lines);
                        }
                        signers.extend(authors);
                    }
                } else {
                    for commit in &commits {
                        let argv = self.commit_author_cmd(commit);
                        let author = self.find_author(&argv);
                        let Some(first) = author.first() else {
                            continue;
                        };
                        let formatted = self.deduplicate_email(first);
                        let count = re(commit, 0)
                            .map_or(0, |r| all_commits.iter().filter(|c| r.is_match(c)).count());
                        for _ in 0..count {
                            blame_signers.push(formatted.clone());
                        }
                    }
                }
                if !blame_signers.is_empty() {
                    self.vcs_assign("authored lines", total_lines, blame_signers);
                }
            }
            let signers: Vec<String> = signers.iter().map(|s| self.deduplicate_email(s)).collect();
            self.vcs_assign("commits", total_commits, signers);
        } else {
            let signers: Vec<String> = signers.iter().map(|s| self.deduplicate_email(s)).collect();
            self.vcs_assign("modified commits", total_commits, signers);
        }
    }

    /// `vcs_add_commit_signers`.
    pub fn vcs_add_commit_signers(&mut self, commit: &str, desc: &str) {
        if self.vcs_exists() == Kind::None {
            return;
        }
        let argv = self.commit_signers_cmd(commit);
        let (_, signers, _, _) = self.find_signers(&argv, "");
        let signers: Vec<String> = signers.iter().map(|s| self.deduplicate_email(s)).collect();
        self.vcs_assign(desc, 1, signers);
    }

    /// `save_commits_by_author`.
    pub fn save_commits_by_author(&mut self, lines: &[String]) {
        let kind = self.vcs.kind;
        let (author_re, commit_re, subject_re) = (
            re(kind.author_pattern(), 0).expect("author"),
            re(kind.commit_pattern(), 0).expect("commit"),
            re(kind.subject_pattern(), 0).expect("subject"),
        );
        let mut authors = Vec::new();
        let mut commits = Vec::new();
        let mut subjects = Vec::new();
        for line in lines {
            if let Some(m) = author_re.find(line) {
                let a = m.str(1).to_owned();
                authors.push(self.deduplicate_email(&a));
            }
            if let Some(m) = commit_re.find(line) {
                commits.push(m.str(1).to_owned());
            }
            if let Some(m) = subject_re.find(line) {
                subjects.push(m.str(1).to_owned());
            }
        }
        for (i, author) in authors.iter().enumerate() {
            let commit = commits.get(i).cloned().unwrap_or_default();
            let subject = subjects.get(i).cloned().unwrap_or_default();
            let entry = self.commit_author.entry(author.clone()).or_default();
            if !entry.iter().any(|(c, s)| *c == commit && *s == subject) {
                entry.push((commit, subject));
            }
        }
    }

    /// `save_commits_by_signer`.
    pub fn save_commits_by_signer(&mut self, lines: &[String]) {
        let kind = self.vcs.kind;
        let commit_re = re(kind.commit_pattern(), 0).expect("commit");
        let subject_re = re(kind.subject_pattern(), 0).expect("subject");
        let sig_re = re(&format!(r"^[ \t]*{}.*@.*$", self.signature_pattern), 0);
        let mut commit = String::new();
        let mut subject = String::new();
        for line in lines {
            if let Some(m) = commit_re.find(line) {
                commit = m.str(1).to_owned();
            }
            if let Some(m) = subject_re.find(line) {
                subject = m.str(1).to_owned();
            }
            if sig_re.as_ref().is_some_and(|r| r.is_match(line)) {
                let (types, signers) = self.extract_signatures(std::slice::from_ref(line));
                let signer = self.deduplicate_email(&signers[0]);
                let kind_ = types[0].clone();
                let entry = self.commit_signer.entry(signer).or_default();
                if !entry
                    .iter()
                    .any(|(c, s, t)| *c == commit && *s == subject && *t == kind_)
                {
                    entry.push((commit.clone(), subject.clone(), kind_));
                }
            }
        }
    }
}

/// Perl's numeric value of a string: the leading integer part.
fn perl_num(s: &str) -> i64 {
    s.cap(r"^\s*([-+]?\d+)")
        .and_then(|m| m.str(1).parse().ok())
        .unwrap_or(0)
}
